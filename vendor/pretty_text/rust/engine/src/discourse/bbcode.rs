//! bbcode-block.js and bbcode-inline.js

use crate::mdit::block::StateBlock;
use crate::mdit::inline::{self, Delimiter, StateInline};
use crate::mdit::token::Token;
use crate::mdit::utils::*;
use crate::mdit::MarkdownIt;
use regex::Regex;
use std::collections::HashMap;
use std::sync::LazyLock;

#[derive(Clone, Debug, Default)]
pub struct BBTag {
    pub tag: String,
    pub closing: bool,
    pub length: usize,
    /// Ordered attributes; `_default` is the `[tag=value]` form.
    pub attrs: Vec<(String, String)>,
    pub has_attrs: bool,
    /// Where an inline tag starts in its source.
    pub pos: usize,
}

impl BBTag {
    pub fn attr(&self, k: &str) -> Option<&str> {
        self.attrs.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str())
    }
}

const QUOTE_PAIRS: &[(char, char)] = &[
    ('"', '"'),
    ('\'', '\''),
    ('\u{ab}', '\u{bb}'),
    ('\u{201c}', '\u{201d}'),
    ('\u{201d}', '\u{201d}'),
    ('\u{2018}', '\u{2019}'),
    ('\u{201e}', '\u{201c}'),
    ('\u{201a}', '\u{2019}'),
    ('\u{2039}', '\u{203a}'),
];

fn is_quote_char(c: char) -> bool {
    QUOTE_PAIRS.iter().any(|&(a, b)| a == c || b == c)
}

fn is_line_term(c: char) -> bool {
    matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}')
}

fn is_name_byte(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_' || c == b'-'
}

fn trailing_space_only(src: &str, start: usize, max: usize) -> bool {
    for c in src[start.min(max)..max].chars() {
        if c == '\n' {
            return true;
        }
        if !is_white_space(c as u32) {
            return false;
        }
    }
    true
}

/// Matches `(?:QUOTED|[^\s\]]+)` at `p`; returns (end, captured value).
fn match_value(t: &str, p: usize) -> Option<(usize, usize, usize)> {
    let c0 = t[p..].chars().next()?;
    for &(open, close) in QUOTE_PAIRS {
        if c0 == open {
            let inner = p + open.len_utf8();
            if let Some(off) = t[inner..].find([open, close]) {
                if off > 0 && t[inner + off..].starts_with(close) {
                    let end = inner + off + close.len_utf8();
                    return Some((end, inner, inner + off));
                }
            }
        }
    }
    let mut e = p;
    for c in t[p..].chars() {
        if is_js_space(c) || c == ']' {
            break;
        }
        e += c.len_utf8();
    }
    if e > p {
        Some((e, p, e))
    } else {
        None
    }
}

/// Greedy match of `BBCODE_TAG_REGEXP` at the start of `t` (which begins with `[`).
fn match_open_tag(t: &str) -> Option<usize> {
    let b = t.as_bytes();
    if b.first() != Some(&b'[') {
        return None;
    }
    let mut p = 1;
    let mut any = false;
    loop {
        // inner: ([-\w]+(=value)?)+
        let mut inner_any = false;
        loop {
            let s = p;
            while p < b.len() && is_name_byte(b[p]) {
                p += 1;
            }
            if p == s {
                break;
            }
            inner_any = true;
            if p < b.len() && b[p] == b'=' {
                if let Some((e, _, _)) = match_value(t, p + 1) {
                    p = e;
                }
            }
        }
        if !inner_any {
            break;
        }
        any = true;
        while let Some(c) = t[p..].chars().next() {
            if is_js_space(c) {
                p += c.len_utf8();
            } else {
                break;
            }
        }
    }
    if any {
        Some(p)
    } else {
        None
    }
}

pub fn parse_bbcode_tag(src: &str, start: usize, max: usize, multiline: bool) -> Option<BBTag> {
    let t = &src[start..max];
    let tb = t.as_bytes();
    if tb.first() != Some(&b'[') || memchr::memchr(b']', tb).is_none() {
        return None;
    }
    // CASE 1: \[\/([-\w]+)\]
    if tb.len() > 1 && tb[1] == b'/' {
        let mut p = 2;
        while p < tb.len() && is_name_byte(tb[p]) {
            p += 1;
        }
        if p > 2 && p < tb.len() && tb[p] == b']' {
            if multiline && !trailing_space_only(src, start + p + 1, max) {
                return None;
            }
            return Some(BBTag { tag: t[2..p].to_ascii_lowercase(), closing: true, length: p + 1, ..Default::default() });
        }
    }
    // CASE 2: \[(quote|details)=([^QM].+?)\]  /i
    for name in ["quote", "details"] {
        let n = name.len();
        if tb.len() > n + 2 && tb[1..1 + n].eq_ignore_ascii_case(name.as_bytes()) && tb[1 + n] == b'=' {
            let v0 = n + 2;
            let c0 = t[v0..].chars().next().unwrap();
            if !is_quote_char(c0) {
                let after = v0 + c0.len_utf8();
                // .+? then ]
                let mut found = None;
                let mut first = true;
                for (i, c) in t[after..].char_indices() {
                    if is_line_term(c) {
                        break;
                    }
                    if c == ']' && !first {
                        found = Some(after + i);
                        break;
                    }
                    first = false;
                }
                if let Some(close) = found {
                    if multiline && !trailing_space_only(src, start + close + 1, max) {
                        return None;
                    }
                    return Some(BBTag {
                        tag: t[1..1 + n].to_string(),
                        closing: false,
                        length: close + 1,
                        attrs: vec![("_default".into(), t[v0..close].to_string())],
                        has_attrs: true,
                        pos: 0,
                    });
                }
            }
        }
    }
    // CASE 3
    let blen = match_open_tag(t)?;
    if tb.len() <= blen || tb[blen] != b']' {
        return None;
    }
    let bbcode = &t[..blen];
    let bb = bbcode.as_bytes();
    let mut r: Option<BBTag> = None;
    let mut p = 0;
    // BBCODE_ATTR_REGEXP, global
    loop {
        while p < bb.len() && !is_name_byte(bb[p]) {
            p += 1;
        }
        if p >= bb.len() {
            break;
        }
        let ks = p;
        while p < bb.len() && is_name_byte(bb[p]) {
            p += 1;
        }
        let key = &bbcode[ks..p];
        let mut value: Option<&str> = None;
        if p < bb.len() && bb[p] == b'=' {
            if let Some((e, vs, ve)) = match_value(bbcode, p + 1) {
                value = Some(&bbcode[vs..ve]);
                p = e;
            }
        }
        match r.as_mut() {
            None => {
                if ks != 1 {
                    return None;
                }
                let mut tag = BBTag { tag: key.to_ascii_lowercase(), length: blen + 1, has_attrs: true, ..Default::default() };
                if let Some(v) = value.filter(|v| !v.is_empty()) {
                    tag.attrs.push(("_default".into(), js_trim(v).to_string()));
                }
                r = Some(tag);
            }
            Some(tag) => {
                let v = value.map(|v| js_trim(v).to_string()).unwrap_or_default();
                if let Some(e) = tag.attrs.iter_mut().find(|(n, _)| n == key) {
                    e.1 = v;
                } else {
                    tag.attrs.push((key.to_string(), v));
                }
            }
        }
    }
    let r = r?;
    if multiline && !trailing_space_only(src, start + blen + 1, max) {
        return None;
    }
    Some(r)
}

pub fn camel_case_to_dash(s: &str) -> String {
    let c: Vec<char> = s.chars().collect();
    let mut out = String::new();
    for i in 0..c.len() {
        out.push(c[i]);
        if c[i].is_ascii_alphabetic() && i + 1 < c.len() && c[i + 1].is_ascii_uppercase() {
            out.push('-');
        }
    }
    out.to_lowercase()
}

pub fn apply_data_attributes(token: &mut Token, attrs: &[(String, String)], default_name: Option<&str>) {
    let mut list: Vec<(String, String)> = attrs.iter().filter(|(k, _)| k != "_default").cloned().collect();
    if let (Some(d), Some(n)) = (attrs.iter().find(|(k, _)| k == "_default").map(|x| x.1.clone()), default_name) {
        if !d.is_empty() {
            if let Some(e) = list.iter_mut().find(|(k, _)| k == n) {
                e.1 = d;
            } else {
                list.push((n.to_string(), d));
            }
        }
    }
    // Object.keys(attrs).sort(): JS sorts by UTF-16 code units.
    list.sort_by(|a, b| a.0.encode_utf16().cmp(b.0.encode_utf16()));
    for (k, v) in list {
        let value = escape_html(&v);
        let key: String = k.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').collect();
        let key = camel_case_to_dash(&key);
        if !value.is_empty() && key.len() > 1 {
            token.attr_set(format!("data-{key}"), value);
        }
    }
}

// ------------------------------------------------------------ block rules

#[derive(Clone, Copy, PartialEq)]
pub enum BlockKind {
    Quote,
    Grid,
    Wrap,
    Excerpt,
    Code,
}

fn block_rule_for(tag: &str, md: &MarkdownIt) -> Option<BlockKind> {
    let on = |name: &str| md.discourse.features.on(name);
    Some(match tag {
        "quote" if on("quotes") => BlockKind::Quote,
        "grid" if on("image-grid") => BlockKind::Grid,
        "wrap" if on("d-wrap") => BlockKind::Wrap,
        "excerpt" => BlockKind::Excerpt,
        "code" => BlockKind::Code,
        _ => return None,
    })
}

fn build_close_matches(state: &StateBlock, from_line: usize, end_line: usize) -> (HashMap<usize, (String, usize, usize)>, usize) {
    let mut matches = HashMap::new();
    let mut stacks: HashMap<String, Vec<usize>> = HashMap::new();
    let mut reachable = end_line;
    for line in from_line..end_line {
        let start = state.b_marks[line] + state.t_shift[line];
        let max = state.e_marks[line];
        if start < max && state.s_count[line] < state.blk_indent {
            reachable = line;
            break;
        }
        if state.byte(start) != b'[' {
            continue;
        }
        if state.s_count[line] - state.blk_indent >= 4 {
            continue;
        }
        let Some(tag) = parse_bbcode_tag(state.src, start, max, true) else { continue };
        if tag.closing {
            if let Some(st) = stacks.get_mut(&tag.tag) {
                if let Some(open) = st.pop() {
                    matches.insert(open, (tag.tag.clone(), line, tag.length));
                }
            }
        } else {
            stacks.entry(tag.tag.clone()).or_default().push(line);
        }
    }
    (matches, reachable)
}

fn find_block_close(state: &mut StateBlock, tag: &str, start_line: usize, end_line: usize) -> Option<(usize, usize)> {
    let open_line = start_line - 1;
    let need = match &state.bbcode_cache {
        Some(c) => open_line < c.from_line || open_line >= c.end_line,
        None => true,
    };
    if need {
        let (matches, reach) = build_close_matches(state, open_line, end_line);
        state.bbcode_cache = Some(crate::mdit::block::BbCloseCache { from_line: open_line, end_line: reach.max(open_line + 1), matches });
    }
    let c = state.bbcode_cache.as_ref().unwrap();
    let (t, line, len) = c.matches.get(&open_line)?;
    if t != tag || *line >= end_line {
        return None;
    }
    Some((*line, *len))
}

fn find_inline_close(src: &str, tag: &str, start: usize, max: usize) -> Option<(usize, usize)> {
    let b = src.as_bytes();
    let mut possible = false;
    let mut j = max;
    while j > start + 1 {
        j -= 1;
        if !possible {
            if b[j] == b']' {
                possible = true;
                continue;
            }
            if !src.is_char_boundary(j) {
                continue;
            }
            let c = src[j..].chars().next().unwrap();
            if !is_white_space(c as u32) {
                break;
            }
        } else if b[j] == b'[' {
            let ct = parse_bbcode_tag(src, j, max, false);
            return match ct {
                Some(ct) if ct.closing && ct.tag == tag => Some((j, ct.length)),
                _ => None,
            };
        }
    }
    None
}

enum BlockRuleKind<'a> {
    Core(BlockKind),
    Ext(&'a crate::ext::BbKind),
}

pub fn block_rule(state: &mut StateBlock, start_line: usize, end_line: usize, silent: bool) -> bool {
    let md = state.md;
    let start = state.b_marks[start_line] + state.t_shift[start_line];
    let max = state.e_marks[start_line];
    if state.byte(start) != b'[' {
        return false;
    }
    let Some(info) = parse_bbcode_tag(state.src, start, max, false) else { return false };
    if info.closing {
        return false;
    }
    let kind = match block_rule_for(&info.tag, md) {
        Some(k) => BlockRuleKind::Core(k),
        None => match crate::ext::bb_block_rule(md, &info.tag) {
            Some(k) => BlockRuleKind::Ext(k),
            None => return false,
        },
    };
    if silent {
        return true;
    }
    // (close start, close length, close line, block)
    let close: (usize, usize, Option<usize>, bool) = match find_inline_close(state.src, &info.tag, start + info.length, max) {
        Some((s, l)) => (s, l, None, false),
        None => {
            if !trailing_space_only(state.src, start + info.length, max) {
                return false;
            }
            match find_block_close(state, &info.tag, start_line + 1, end_line) {
                Some((line, len)) => (0, len, Some(line), true),
                None => return false,
            }
        }
    };
    if !close.3 && close.0 + close.1 < max {
        return false;
    }
    let next_line = close.2.unwrap_or(start_line);
    let old_parent = state.parent_type;
    let old_line_max = state.line_max;
    state.line_max = next_line;

    let kind = match kind {
        BlockRuleKind::Core(k) => k,
        BlockRuleKind::Ext(k) => {
            if !ext_block(state, k, &info, start, start_line, next_line, close) {
                return false;
            }
            state.parent_type = old_parent;
            state.line_max = old_line_max;
            state.line = next_line + 1;
            return true;
        }
    };

    if kind == BlockKind::Code {
        let content =
            if start_line == next_line { state.src[start + info.length..close.0].to_string() } else { state.get_lines(start_line + 1, next_line, 0, false) };
        state.push("fence", "code", 0).content = content;
    } else {
        match kind {
            BlockKind::Quote => super::features::quote_before(state, &info),
            BlockKind::Grid => {
                let t = state.push("bbcode_open", "div", 1);
                t.attrs = vec![("class".into(), "d-image-grid".into())];
                if info.has_attrs {
                    let mode = info.attr("mode").map(|m| if m == "grid" || m == "carousel" { m.to_string() } else { "grid".to_string() });
                    if let Some(m) = mode.filter(|m| !m.is_empty()) {
                        apply_data_attributes(t, &[("mode".into(), m)], None);
                    }
                }
            }
            BlockKind::Wrap => {
                let t = state.push("wrap_open", "div", 1);
                t.attrs = vec![("class".into(), "d-wrap".into())];
                apply_data_attributes(t, &info.attrs, Some("wrap"));
            }
            BlockKind::Excerpt => {
                let t = state.push("wrap_bbcode", "div", 1);
                t.attrs = vec![("class".into(), "excerpt".into())];
            }
            BlockKind::Code => unreachable!(),
        }
        let markup = state.src[start..start + info.length].to_string();
        let last = state.tokens.last_mut().unwrap();
        last.map = Some([start_line, next_line]);
        last.markup = markup;
        last.meta_bbcode_tag = Some(info.tag.clone());
        if close.3 {
            state.tokenize(start_line + 1, next_line);
        } else {
            state.push("paragraph_open", "p", 1).map = Some([start_line, start_line]);
            let content = state.src[start + info.length..close.0].to_string();
            let t = state.push("inline", "", 0);
            t.children = Some(Vec::new());
            t.map = Some([start_line, start_line]);
            t.content = content;
            state.push("paragraph_close", "p", -1);
        }
        match kind {
            BlockKind::Excerpt => {
                state.push("wrap_bbcode", "div", -1);
            }
            BlockKind::Quote => {
                state.push("bbcode_close", "blockquote", -1);
                state.push("bbcode_close", "aside", -1);
            }
            BlockKind::Grid => {
                state.push("bbcode_close", "div", -1);
            }
            BlockKind::Wrap => {
                state.push("wrap_close", "div", -1);
            }
            BlockKind::Code => {}
        }
    }
    state.parent_type = old_parent;
    state.line_max = old_line_max;
    state.line = next_line + 1;
    true
}

/// A block bbcode rule from an extension, after the close tag is found (bbcode-block.js `applyBBCode`).
fn ext_block(
    state: &mut StateBlock,
    kind: &crate::ext::BbKind,
    info: &BBTag,
    start: usize,
    start_line: usize,
    next_line: usize,
    close: (usize, usize, Option<usize>, bool),
) -> bool {
    use crate::ext::BbKind;
    if let BbKind::Replace(plugin) = kind {
        let content =
            if start_line == next_line { state.src[start + info.length..close.0].to_string() } else { state.get_lines(start_line + 1, next_line, 0, false) };
        // Like bbcode-block.js, a refused replacement leaves `lineMax` as it is.
        let Some(tokens) = crate::ext::bb_replace(state.md, *plugin, info, &content) else { return false };
        for t in tokens {
            state.push_token(t);
        }
        return true;
    }
    let mut wrap_tag = None;
    match kind {
        BbKind::Hooks { plugin, track, .. } => crate::ext::bb_open(state, *plugin, info, track),
        BbKind::Wrap(w) => {
            let mut split = w.split('.');
            let tag = split.next().unwrap_or("").to_string();
            let class = split.collect::<Vec<_>>().join(" ");
            let mut t = Token::new("wrap_bbcode", tag.clone(), 1);
            if !class.is_empty() {
                t.attrs = vec![("class".into(), class)];
            }
            state.push_token(t);
            wrap_tag = Some(tag);
        }
        BbKind::Replace(_) => unreachable!(),
    }
    let Some(opener) = state.tokens.len().checked_sub(1) else { return true };
    let markup = state.src[start..start + info.length].to_string();
    let last = &mut state.tokens[opener];
    last.map = Some([start_line, next_line]);
    last.markup = markup;
    last.meta_bbcode_tag = Some(info.tag.clone());
    if close.3 {
        state.tokenize(start_line + 1, next_line);
    } else {
        state.push("paragraph_open", "p", 1).map = Some([start_line, start_line]);
        let content = state.src[start + info.length..close.0].to_string();
        let t = state.push("inline", "", 0);
        t.children = Some(Vec::new());
        t.map = Some([start_line, start_line]);
        t.content = content;
        state.push("paragraph_close", "p", -1);
    }
    if let Some(tag) = wrap_tag {
        state.push_token(Token::new("wrap_bbcode", tag, -1));
    }
    if let BbKind::Hooks { plugin, following, .. } = kind {
        crate::ext::bb_close(state, *plugin, info, opener, *following);
    }
    true
}

// ------------------------------------------------------------ inline rules

fn inline_rule_for(tag: &str, md: &MarkdownIt) -> Option<&'static str> {
    // replace rules return their name; wrap rules return "span.bbcode-x"
    Some(match tag {
        "wrap" if md.discourse.features.on("d-wrap") => "wrap",
        "code" => "code",
        "url" => "url",
        "email" => "email",
        "img" => "img",
        "b" => "span.bbcode-b",
        "i" => "span.bbcode-i",
        "u" => "span.bbcode-u",
        "s" => "span.bbcode-s",
        _ => return None,
    })
}

pub fn inline_tokenize(state: &mut StateInline, silent: bool) -> bool {
    let pos = state.pos;
    if silent || state.byte(pos) != b'[' {
        return false;
    }
    // ^\[\/?([-\w]+)
    let b = state.src.as_bytes();
    let mut p = pos + 1;
    if p < state.pos_max && b[p] == b'/' {
        p += 1;
    }
    let ns = p;
    while p < state.pos_max && is_name_byte(b[p]) {
        p += 1;
    }
    if p == ns {
        return false;
    }
    let md = state.md;
    let lower = state.src[ns..p].to_ascii_lowercase();
    let (rule, ext_replace) = match inline_rule_for(&lower, md) {
        Some(r) => (r, None),
        None => match crate::ext::bb_inline_rule(md, &lower) {
            Some(crate::ext::BbKind::Replace(plugin)) => ("", Some(*plugin)),
            Some(_) => ("span.", None),
            None => return false,
        },
    };
    let close = format!("[/{lower}]");
    if state.bb_unclosed.get(&close).is_some_and(|&(start, max)| pos >= start && state.pos_max <= max) {
        return false;
    }
    let Some(mut info) = parse_bbcode_tag(state.src, pos, state.pos_max, false) else { return false };
    info.pos = pos;

    if !rule.starts_with("span.") {
        if info.closing {
            return false;
        }
        let from = pos + info.length;
        let mut found = None;
        let mut i = state.src[from..].find("[/").map(|x| x + from);
        while let Some(ii) = i {
            if ii + close.len() > state.pos_max {
                break;
            }
            if state.src.as_bytes()[ii..ii + close.len()].eq_ignore_ascii_case(close.as_bytes()) {
                found = Some(ii);
                break;
            }
            i = state.src[ii + 1..].find("[/").map(|x| x + ii + 1);
        }
        let Some(i) = found else {
            let start = if state.src[pos..from].to_ascii_lowercase().contains(&close) { from } else { pos };
            state.bb_unclosed.insert(close, (start, state.pos_max));
            return false;
        };
        let content = state.src[pos + info.length..i].to_string();
        let replaced = match ext_replace {
            Some(plugin) => match crate::ext::bb_replace(md, plugin, &info, &content) {
                Some(tokens) => {
                    for t in tokens {
                        state.push_token(t);
                    }
                    true
                }
                None => false,
            },
            None => inline_replace(state, rule, &info, &content),
        };
        if replaced {
            state.pos = i + close.len();
            return true;
        }
        return false;
    }

    if info.closing && state.tokens.last().map(|t| t.meta_bbcode_text).unwrap_or(false) {
        state.push("text", "", 0);
    }
    let content = state.src[pos..pos + info.length].to_string();
    let t = state.push("text", "", 0);
    t.content = content;
    t.meta_bbcode_text = true;
    let token = state.tokens.len() - 1;
    let marker = state.bb_marker(&info.tag);
    let closing = info.closing;
    let len = info.length;
    state.delimiters().push(Delimiter { marker, length: 0, token, end: -1, open: !closing, close: closing, bb: Some(Box::new(info)) });
    state.pos = pos + len;
    true
}

fn inline_replace(state: &mut StateInline, rule: &str, info: &BBTag, content: &str) -> bool {
    match rule {
        "wrap" => {
            let mut t = Token::new("wrap_open", "span", 1);
            t.attrs = vec![("class".into(), "d-wrap".into())];
            apply_data_attributes(&mut t, &info.attrs, Some("wrap"));
            state.push_token(t);
            if !content.is_empty() {
                state.push("text", "", 0).content = content.to_string();
            }
            state.push("wrap_close", "span", -1);
            true
        }
        "code" => {
            state.push("code_inline", "code", 0).content = content.to_string();
            true
        }
        "url" => {
            let mut tokens = Vec::new();
            inline::parse(content, state.md, state.env, &mut tokens);
            let mut url: Option<String> = info.attr("_default").filter(|s| !s.is_empty()).map(String::from);
            if url.is_none() {
                for t in &tokens {
                    if t.is("link_open") {
                        if let Some(h) = t.attr_get("href") {
                            url = Some(h.to_string());
                        }
                        if url.as_deref().map(|u| !u.is_empty()).unwrap_or(false) {
                            break;
                        }
                    }
                    if t.is("text") {
                        url = Some(t.content.clone());
                        break;
                    }
                }
            }
            // `md.linkify` is the LinkifyIt instance, so this branch always runs.
            let mut m = None;
            if let Some(u) = url.as_deref().filter(|u| !u.is_empty() && !u.contains(' ')) {
                m = state.md.linkify.match_at_start(u).or_else(|| state.md.linkify.match_at_start(&format!("https://{u}")));
            }
            let url = m.map(|m| m.url);
            let has = url.as_deref().map(|u| !u.is_empty()).unwrap_or(false);
            if has {
                let t = state.push("link_open", "a", 0);
                t.attrs = vec![("href".into(), url.unwrap()), ("data-bbcode".into(), "true".into())];
                t.nesting = 1;
            }
            for t in tokens {
                if t.is("link_open") || t.is("link_close") {
                    continue;
                }
                state.tokens.push(t);
            }
            if has {
                let t = state.push("link_close", "a", 0);
                t.nesting = -1;
            }
            true
        }
        "email" => {
            let email = info.attr("_default").filter(|s| !s.is_empty()).unwrap_or(content).to_string();
            let t = state.push("link_open", "a", 1);
            t.attrs = vec![("href".into(), format!("mailto:{email}")), ("data-bbcode".into(), "true".into())];
            state.push("text", "", 0).content = content.to_string();
            state.push("link_close", "a", -1);
            true
        }
        "img" => {
            let t = state.push("image", "img", 0);
            t.attrs = vec![("src".into(), content.to_string()), ("alt".into(), String::new())];
            t.children = Some(Vec::new());
            true
        }
        _ => false,
    }
}

/// In `**[u]f[/u]**oo`, markdown-it sees the closing bracket as punctuation, so the asterisks don't pair up.
/// This lets them when the same number of asterisks wraps both tags, with no other delimiters inside.
pub fn underline_emphasis(state: &mut StateInline) {
    static STARTS_WITH_LETTER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[\p{L}\p{N}]").unwrap());
    static ENDS_WITH_LETTER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[\p{L}\p{N}\p{M}]$").unwrap());
    let src = state.src;
    let delimiters = &mut state.delim_lists[0];
    for i in 1..delimiters.len().saturating_sub(2) {
        let [left, open, close, right] = &delimiters[i - 1..=i + 2] else { unreachable!() };
        let (Some(open_tag), Some(close_tag)) = (&open.bb, &close.bb) else { continue };
        if open_tag.tag != "u" || !open.open || close_tag.tag != "u" || !close.close {
            continue;
        }
        if left.marker != '*' as u32
            || right.marker != '*' as u32
            || left.length != right.length
            || left.token + 1 != open.token
            || right.token != close.token + 1
            || (left.open && right.close)
        {
            continue;
        }
        let text = &src[open_tag.pos + open_tag.length..close_tag.pos];
        if (!left.open && !STARTS_WITH_LETTER.is_match(text)) || (!right.close && !ENDS_WITH_LETTER.is_match(text)) {
            continue;
        }
        for n in 0..left.length {
            delimiters[i - 1 - n].open = true;
            delimiters[i + 2 + n].close = true;
        }
    }
}

pub fn inline_post_process(state: &mut StateInline) {
    let max = state.delim_lists[0].len();
    if max == 0 {
        return;
    }
    for i in 0..max - 1 {
        let d = &state.delim_lists[0][i];
        let Some(info) = &d.bb else { continue };
        if d.end == -1 {
            continue;
        }
        let rule = match inline_rule_for(&info.tag, state.md) {
            Some(r) => r,
            None => match crate::ext::bb_inline_rule(state.md, &info.tag) {
                Some(crate::ext::BbKind::Wrap(w)) => w.as_str(),
                _ => "span",
            },
        };
        let wrap_tag = rule.split('.').next().unwrap_or("").to_string();
        let class = rule.split('.').skip(1).collect::<Vec<_>>().join(" ");
        let ttype_open = format!("bbcode_{}_open", info.tag);
        let ttype_close = format!("bbcode_{}_close", info.tag);
        let (st, et) = (d.token, state.delim_lists[0][d.end as usize].token);
        let t = &mut state.tokens[st];
        t.ttype = ttype_open.into();
        t.tag = wrap_tag.clone().into();
        if !class.is_empty() {
            t.attrs = vec![("class".into(), class)];
        }
        t.nesting = 1;
        t.markup = std::mem::take(&mut t.content);
        let t = &mut state.tokens[et];
        t.ttype = ttype_close.into();
        t.tag = wrap_tag.into();
        t.nesting = -1;
        t.markup = String::new();
        t.content = String::new();
    }
}
