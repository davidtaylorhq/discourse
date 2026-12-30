use super::block::HTML_OPEN_CLOSE_TAG_RE;
use super::token::Token;
use super::utils::*;
use super::{Env, MarkdownIt};
use std::collections::HashMap;

pub type InlineRule = fn(&mut StateInline, bool) -> bool;
pub type InlineRule2 = fn(&mut StateInline);

#[derive(Clone, Debug)]
pub struct Delimiter {
    pub marker: u32,
    pub length: usize,
    pub token: usize,
    pub end: isize,
    pub open: bool,
    pub close: bool,
    /// Inline bbcode tag info (Discourse).
    pub bb: Option<Box<crate::discourse::bbcode::BBTag>>,
}

pub const BB_MARKER_BASE: u32 = 0x20_0000;

pub struct StateInline<'a> {
    pub src: &'a str,
    pub md: &'a MarkdownIt,
    pub env: &'a mut Env,
    pub tokens: &'a mut Vec<Token>,
    pub pos: usize,
    pub pos_max: usize,
    pub level: i32,
    pub pending: String,
    pub pending_level: i32,
    /// Where `skip_token` got to from each position, 0 when it hasn't been there.
    pub cache: Vec<u32>,
    pub backticks: HashMap<usize, usize>,
    pub backticks_scanned: bool,
    pub skip_html_special: bool,
    pub link_level: i32,
    /// Delimiter lists; index 0 is the top-level list.
    pub delim_lists: Vec<Vec<Delimiter>>,
    pub cur_delims: usize,
    prev_delims: Vec<usize>,
    pub bb_markers: Vec<String>,
    /// Closing bbcode tags that a search didn't find, with the range it looked in.
    pub bb_unclosed: HashMap<String, (usize, usize)>,
}

impl<'a> StateInline<'a> {
    pub fn new(src: &'a str, md: &'a MarkdownIt, env: &'a mut Env, tokens: &'a mut Vec<Token>) -> Self {
        StateInline {
            src,
            md,
            env,
            tokens,
            pos: 0,
            pos_max: src.len(),
            level: 0,
            pending: String::new(),
            pending_level: 0,
            cache: Vec::new(),
            backticks: HashMap::new(),
            backticks_scanned: false,
            skip_html_special: false,
            link_level: 0,
            delim_lists: vec![Vec::new()],
            cur_delims: 0,
            prev_delims: Vec::new(),
            bb_markers: Vec::new(),
            bb_unclosed: HashMap::new(),
        }
    }

    #[inline]
    pub fn byte(&self, pos: usize) -> u8 {
        *self.src.as_bytes().get(pos).unwrap_or(&0)
    }

    pub fn delimiters(&mut self) -> &mut Vec<Delimiter> {
        let i = self.cur_delims;
        &mut self.delim_lists[i]
    }

    pub fn push_pending(&mut self) {
        let mut t = Token::new("text", "", 0);
        t.content = std::mem::take(&mut self.pending);
        t.level = self.pending_level;
        self.tokens.push(t);
    }

    pub fn push(&mut self, ttype: impl Into<super::token::Str>, tag: impl Into<super::token::Str>, nesting: i8) -> &mut Token {
        let t = Token::new(ttype, tag, nesting);
        self.push_token(t)
    }

    pub fn push_token(&mut self, mut t: Token) -> &mut Token {
        if !self.pending.is_empty() {
            self.push_pending();
        }
        let nesting = t.nesting;
        if nesting < 0 {
            self.level -= 1;
            self.cur_delims = self.prev_delims.pop().unwrap_or(0);
        }
        t.level = self.level;
        if nesting > 0 {
            self.level += 1;
            self.prev_delims.push(self.cur_delims);
            self.delim_lists.push(Vec::new());
            self.cur_delims = self.delim_lists.len() - 1;
        }
        self.pending_level = self.level;
        self.tokens.push(t);
        self.tokens.last_mut().unwrap()
    }

    pub fn scan_delims(&self, start: usize, can_split_word: bool) -> (bool, bool, usize) {
        let max = self.pos_max;
        let marker = self.byte(start);
        let last_char = if start == 0 { 0x20 } else { char_before(self.src, start).map(|c| c as u32).unwrap_or(0x20) };
        let mut pos = start;
        while pos < max && self.byte(pos) == marker {
            pos += 1;
        }
        let count = pos - start;
        let next_char = if pos < max { char_at(self.src, pos) } else { 0x20 };
        let lp = is_md_ascii_punct(last_char) || is_punct_char(from_code_point(last_char));
        let np = is_md_ascii_punct(next_char) || is_punct_char(from_code_point(next_char));
        let lw = is_white_space(last_char);
        let nw = is_white_space(next_char);
        let left = !nw && (!np || lw || lp);
        let right = !lw && (!lp || nw || np);
        let can_open = left && (can_split_word || !right || lp);
        let can_close = right && (can_split_word || !left || np);
        (can_open, can_close, count)
    }

    pub fn bb_marker(&mut self, tag: &str) -> u32 {
        let idx = match self.bb_markers.iter().position(|t| t == tag) {
            Some(i) => i,
            None => {
                self.bb_markers.push(tag.to_string());
                self.bb_markers.len() - 1
            }
        };
        BB_MARKER_BASE + idx as u32
    }

    /// Delimiter list indices in the order markdown-it visits them.
    pub fn all_delim_lists(&self) -> std::ops::Range<usize> {
        0..self.delim_lists.len()
    }
}

// ------------------------------------------------------------ parser

#[inline]
fn call(r: super::ruler::Rule<InlineRule>, state: &mut StateInline, silent: bool) -> bool {
    match r {
        super::ruler::Rule::Native(f) => f(state, silent),
        super::ruler::Rule::Ext(i) => crate::ext::run_inline(state, i, silent),
    }
}

pub fn skip_token(state: &mut StateInline) {
    let pos = state.pos;
    match state.cache.get(pos) {
        Some(0) => {}
        Some(&p) => {
            state.pos = p as usize;
            return;
        }
        None => state.cache.resize(state.src.len() + 1, 0),
    }
    let md = state.md;
    let rules = md.inline_rules.get_rules("");
    let mut ok = false;
    if (state.level as usize) < md.options.max_nesting as usize {
        for r in rules {
            state.level += 1;
            ok = call(*r, state, true);
            state.level -= 1;
            if ok {
                assert!(pos < state.pos, "inline rule didn't increment state.pos");
                break;
            }
        }
    } else {
        state.pos = state.pos_max;
    }
    if !ok {
        state.pos += char_len_at(state.src, state.pos);
    }
    state.cache[pos] = state.pos as u32;
}

#[inline]
fn char_len_at(s: &str, pos: usize) -> usize {
    s[pos..].chars().next().map(|c| c.len_utf8()).unwrap_or(1)
}

pub fn tokenize(state: &mut StateInline) {
    let md = state.md;
    let rules = md.inline_rules.get_rules("");
    let end = state.pos_max;
    let max_nesting = md.options.max_nesting;
    while state.pos < end {
        let prev = state.pos;
        let mut ok = false;
        if state.level < max_nesting {
            for r in rules {
                ok = call(*r, state, false);
                if ok {
                    assert!(prev < state.pos, "inline rule didn't increment state.pos");
                    break;
                }
            }
        }
        if ok {
            if state.pos >= end {
                break;
            }
            continue;
        }
        let l = char_len_at(state.src, state.pos);
        let p = state.pos;
        state.pending.push_str(&state.src[p..p + l]);
        state.pos += l;
    }
    if !state.pending.is_empty() {
        state.push_pending();
    }
}

pub fn parse(src: &str, md: &MarkdownIt, env: &mut Env, out: &mut Vec<Token>) {
    let in_image_rule = std::mem::take(&mut env.budget.in_image_rule);
    let in_image_alt = std::mem::replace(&mut env.budget.in_image_alt, in_image_rule);
    parse_inner(src, md, env, out);
    env.budget.in_image_alt = in_image_alt;
    env.budget.in_image_rule = in_image_rule;
}

fn parse_inner(src: &str, md: &MarkdownIt, env: &mut Env, out: &mut Vec<Token>) {
    let mut state = StateInline::new(src, md, env, out);
    tokenize(&mut state);
    for r in md.inline_rules2.get_rules("") {
        if let super::ruler::Rule::Native(f) = *r {
            f(&mut state);
        }
    }
}

// ------------------------------------------------------------ helpers

pub fn parse_link_label(state: &mut StateInline, start: usize, disable_nested: bool) -> isize {
    let max = state.pos_max;
    let old_pos = state.pos;
    state.pos = start + 1;
    let mut level = 1;
    let mut found = false;
    while state.pos < max {
        let marker = state.byte(state.pos);
        if marker == b']' {
            level -= 1;
            if level == 0 {
                found = true;
                break;
            }
        }
        let prev_pos = state.pos;
        skip_token(state);
        if marker == b'[' {
            if prev_pos == state.pos - 1 {
                level += 1;
            } else if disable_nested {
                state.pos = old_pos;
                return -1;
            }
        }
    }
    let mut label_end = -1;
    if found {
        label_end = state.pos as isize;
    }
    state.pos = old_pos;
    label_end
}

pub struct LinkResult {
    pub ok: bool,
    pub pos: usize,
    pub s: String,
}

pub fn parse_link_destination(s: &str, start: usize, max: usize) -> LinkResult {
    let b = s.as_bytes();
    let byte = |p: usize| *b.get(p).unwrap_or(&0);
    let mut pos = start;
    let mut res = LinkResult { ok: false, pos: 0, s: String::new() };
    if byte(pos) == b'<' {
        pos += 1;
        while pos < max {
            let code = byte(pos);
            if code == b'\n' || code == b'<' {
                return res;
            }
            if code == b'>' {
                res.pos = pos + 1;
                res.s = unescape_all(&s[start + 1..pos]);
                res.ok = true;
                return res;
            }
            if code == b'\\' && pos + 1 < max {
                pos += 2;
                continue;
            }
            pos += 1;
        }
        return res;
    }
    let mut level = 0;
    while pos < max {
        let code = byte(pos);
        if code == b' ' {
            break;
        }
        if code < 0x20 || code == 0x7F {
            break;
        }
        if code == b'\\' && pos + 1 < max {
            if byte(pos + 1) == b' ' {
                pos += 1;
                continue;
            }
            pos += 2;
            continue;
        }
        if code == b'(' {
            level += 1;
            if level > 32 {
                return res;
            }
        }
        if code == b')' {
            if level == 0 {
                break;
            }
            level -= 1;
        }
        pos += 1;
    }
    if start == pos || level != 0 {
        return res;
    }
    // `pos` may land inside a multi-byte character after `\\` + char.
    while !s.is_char_boundary(pos) {
        pos += 1;
    }
    res.s = unescape_all(&s[start..pos]);
    res.pos = pos;
    res.ok = true;
    res
}

#[derive(Clone)]
pub struct TitleResult {
    pub ok: bool,
    pub can_continue: bool,
    pub pos: usize,
    pub s: String,
    pub marker: u8,
}

pub fn parse_link_title(s: &str, start: usize, max: usize, prev: Option<&TitleResult>) -> TitleResult {
    let b = s.as_bytes();
    let byte = |p: usize| *b.get(p).unwrap_or(&0);
    let mut start = start;
    let mut pos = start;
    let mut st = TitleResult { ok: false, can_continue: false, pos: 0, s: String::new(), marker: 0 };
    if let Some(p) = prev {
        st.s = p.s.clone();
        st.marker = p.marker;
    } else {
        if pos >= max {
            return st;
        }
        let mut marker = byte(pos);
        if marker != b'"' && marker != b'\'' && marker != b'(' {
            return st;
        }
        start += 1;
        pos += 1;
        if marker == b'(' {
            marker = b')';
        }
        st.marker = marker;
    }
    while pos < max {
        let code = byte(pos);
        if code == st.marker {
            st.pos = pos + 1;
            st.s.push_str(&unescape_all(&s[start..pos]));
            st.ok = true;
            return st;
        } else if code == b'(' && st.marker == b')' {
            return st;
        } else if code == b'\\' && pos + 1 < max {
            pos += 1;
        }
        pos += 1;
    }
    let mut end = pos.min(s.len());
    while !s.is_char_boundary(end) {
        end += 1;
    }
    st.can_continue = true;
    st.s.push_str(&unescape_all(&s[start..end]));
    st
}

// ------------------------------------------------------------ rules

fn is_terminator_char(c: u8) -> bool {
    matches!(
        c,
        b'\n'
            | b'!'
            | b'#'
            | b'$'
            | b'%'
            | b'&'
            | b'*'
            | b'+'
            | b'-'
            | b':'
            | b'<'
            | b'='
            | b'>'
            | b'@'
            | b'['
            | b'\\'
            | b']'
            | b'^'
            | b'_'
            | b'`'
            | b'{'
            | b'}'
            | b'~'
    )
}

pub fn text(state: &mut StateInline, silent: bool) -> bool {
    let b = state.src.as_bytes();
    let mut pos = state.pos;
    while pos < state.pos_max && !is_terminator_char(b[pos]) {
        pos += 1;
    }
    if pos == state.pos {
        return false;
    }
    if !silent {
        state.pending.push_str(&state.src[state.pos..pos]);
    }
    state.pos = pos;
    true
}

fn is_scheme_char(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'+' || c == b'-' || c == b'.'
}

pub fn linkify(state: &mut StateInline, silent: bool) -> bool {
    if !state.md.options.linkify || state.link_level > 0 {
        return false;
    }
    let pos = state.pos;
    let max = state.pos_max;
    if pos + 3 > max {
        return false;
    }
    if state.byte(pos) != b':' || state.byte(pos + 1) != b'/' || state.byte(pos + 2) != b'/' {
        return false;
    }
    // 30 bytes are at least 10 UTF-16 units.
    let pending = if state.pending.len() >= 30 { 10 } else { js_len(&state.pending) };
    let proto_min = pos - 10.min(pending).min(pos);
    let mut proto_start = pos;
    while proto_start > proto_min && is_scheme_char(state.byte(proto_start - 1)) {
        proto_start -= 1;
    }
    if proto_start == pos || !state.byte(proto_start).is_ascii_alphabetic() {
        return false;
    }
    let proto_len = pos - proto_start;
    let Some(link) = state.md.linkify.match_at_start(&state.src[proto_start..]) else { return false };
    let mut url = link.url;
    if url.len() <= proto_len {
        return false;
    }
    let consumed = url.len();
    while url.ends_with('*') {
        url.pop();
    }
    let consumed = consumed - (consumed - url.len());
    let full_url = state.md.normalize_link(&url);
    if !state.md.validate_link(&full_url) {
        return false;
    }
    if !silent {
        let pl = state.pending.len();
        state.pending.truncate(pl - proto_len);
        let t = state.push("link_open", "a", 1);
        t.attrs = vec![("href".into(), full_url)];
        t.markup = "linkify".into();
        t.info = "auto".into();
        let text = state.md.normalize_link_text(&url);
        let t = state.push("text", "", 0);
        t.content = text;
        let t = state.push("link_close", "a", -1);
        t.markup = "linkify".into();
        t.info = "auto".into();
    }
    state.pos += consumed - proto_len;
    true
}

/// markdown-it `newline`.
pub fn newline(state: &mut StateInline, silent: bool) -> bool {
    newline_impl(state, silent, false)
}

/// Discourse's `newline`, which marks a break followed by spaces with `leading_space`.
pub fn newline_leading_space(state: &mut StateInline, silent: bool) -> bool {
    newline_impl(state, silent, true)
}

fn newline_impl(state: &mut StateInline, silent: bool, mark: bool) -> bool {
    let mut pos = state.pos;
    if state.byte(pos) != b'\n' {
        return false;
    }
    let max = state.pos_max;
    let mut idx: Option<usize> = None;
    if !silent {
        let pb = state.pending.as_bytes();
        let pmax = pb.len() as isize - 1;
        if pmax >= 0 && pb[pmax as usize] == b' ' {
            if pmax >= 1 && pb[pmax as usize - 1] == b' ' {
                let mut ws = pmax as usize - 1;
                while ws >= 1 && pb[ws - 1] == b' ' {
                    ws -= 1;
                }
                state.pending.truncate(ws);
                state.push("hardbreak", "br", 0);
            } else {
                state.pending.pop();
                state.push("softbreak", "br", 0);
            }
        } else {
            state.push("softbreak", "br", 0);
        }
        idx = Some(state.tokens.len() - 1);
    }
    pos += 1;
    while pos < max && (state.byte(pos) == b' ' || state.byte(pos) == b'\t') {
        if let Some(i) = idx.filter(|_| mark) {
            state.tokens[i].leading_space = true;
        }
        pos += 1;
    }
    state.pos = pos;
    true
}

fn is_escaped_char(c: u32) -> bool {
    c < 256 && b"\\!\"#$%&'()*+,./:;<=>?@[]^_`{|}~-".contains(&(c as u8))
}

pub fn escape(state: &mut StateInline, silent: bool) -> bool {
    let mut pos = state.pos;
    let max = state.pos_max;
    if state.byte(pos) != b'\\' {
        return false;
    }
    pos += 1;
    if pos >= max {
        return false;
    }
    let ch1 = state.byte(pos);
    if ch1 == b'\n' {
        if !silent {
            state.push("hardbreak", "br", 0);
        }
        pos += 1;
        while pos < max {
            let c = state.byte(pos);
            if !(c == b' ' || c == b'\t') {
                break;
            }
            pos += 1;
        }
        state.pos = pos;
        return true;
    }
    if ch1 == b' ' {
        if !silent {
            let t = state.push("text_special", "", 0);
            t.content = "\\".into();
            t.markup = "\\".into();
            t.info = "escape".into();
        }
        state.pos = pos;
        return true;
    }
    let c = state.src[pos..].chars().next().unwrap();
    let escaped = &state.src[pos..pos + c.len_utf8()];
    if !silent {
        let orig = format!("\\{escaped}");
        let content = if is_escaped_char(c as u32) { escaped.to_string() } else { orig.clone() };
        let t = state.push("text_special", "", 0);
        t.content = content;
        t.markup = orig;
        t.info = "escape".into();
    }
    state.pos = pos + c.len_utf8();
    true
}

pub fn backtick(state: &mut StateInline, silent: bool) -> bool {
    let start = state.pos;
    if state.byte(start) != b'`' {
        return false;
    }
    let max = state.pos_max;
    let b = state.src.as_bytes();
    let mut pos = start + 1;
    while pos < max && b[pos] == b'`' {
        pos += 1;
    }
    let opener_len = pos - start;
    if !state.backticks_scanned {
        let mut runs = HashMap::new();
        let mut p = 0;
        while let Some(i) = state.src[p..].find('`') {
            let s = p + i;
            let mut e = s + 1;
            while e < b.len() && b[e] == b'`' {
                e += 1;
            }
            runs.insert(e - s, s);
            p = e;
        }
        state.backticks = runs;
        state.backticks_scanned = true;
    }
    let last = state.backticks.get(&opener_len).map(|&x| x as isize).unwrap_or(-1);
    if last >= pos as isize {
        let mut match_end = pos;
        while let Some(i) = state.src[match_end..].find('`') {
            let match_start = match_end + i;
            if match_start >= max {
                break;
            }
            match_end = match_start + 1;
            while match_end < b.len() && b[match_end] == b'`' {
                match_end += 1;
            }
            if match_end > max {
                break;
            }
            if match_end - match_start == opener_len {
                if !silent {
                    let mut content = state.src[pos..match_start].replace('\n', " ");
                    if content.starts_with(' ') && content.ends_with(' ') && content.bytes().any(|c| c != b' ') {
                        content = content[1..content.len() - 1].to_string();
                    }
                    let markup = state.src[start..pos].to_string();
                    let t = state.push("code_inline", "code", 0);
                    t.markup = markup;
                    t.content = content;
                }
                state.pos = match_end;
                return true;
            }
        }
    }
    if !silent {
        state.pending.push_str(&state.src[start..pos]);
    }
    state.pos = pos;
    true
}

pub fn strikethrough_tokenize(state: &mut StateInline, silent: bool) -> bool {
    let start = state.pos;
    let marker = state.byte(start);
    if silent || marker != b'~' {
        return false;
    }
    let (can_open, can_close, length) = state.scan_delims(start, true);
    let mut len = length;
    if len < 2 {
        return false;
    }
    if len % 2 == 1 {
        let t = state.push("text", "", 0);
        t.content = "~".into();
        len -= 1;
    }
    let mut i = 0;
    while i < len {
        let t = state.push("text", "", 0);
        t.content = "~~".into();
        let token = state.tokens.len() - 1;
        state.delimiters().push(Delimiter { marker: b'~' as u32, length: 0, token, end: -1, open: can_open, close: can_close, bb: None });
        i += 2;
    }
    state.pos += length;
    true
}

fn strikethrough_pp_list(state: &mut StateInline, li: usize) {
    let mut lone = Vec::new();
    let max = state.delim_lists[li].len();
    for i in 0..max {
        let sd = &state.delim_lists[li][i];
        if sd.marker != b'~' as u32 || sd.end == -1 {
            continue;
        }
        let ed_tok = state.delim_lists[li][sd.end as usize].token;
        let sd_tok = sd.token;
        let t = &mut state.tokens[sd_tok];
        t.ttype = "s_open".into();
        t.tag = "s".into();
        t.nesting = 1;
        t.markup = "~~".into();
        t.content.clear();
        let t = &mut state.tokens[ed_tok];
        t.ttype = "s_close".into();
        t.tag = "s".into();
        t.nesting = -1;
        t.markup = "~~".into();
        t.content.clear();
        let prev = &state.tokens[ed_tok - 1];
        if prev.is("text") && prev.content == "~" {
            lone.push(ed_tok - 1);
        }
    }
    while let Some(i) = lone.pop() {
        let mut j = i + 1;
        while j < state.tokens.len() && state.tokens[j].is("s_close") {
            j += 1;
        }
        j -= 1;
        if i != j {
            state.tokens.swap(i, j);
        }
    }
}

pub fn strikethrough_post_process(state: &mut StateInline) {
    for li in state.all_delim_lists() {
        strikethrough_pp_list(state, li);
    }
}

pub fn emphasis_tokenize(state: &mut StateInline, silent: bool) -> bool {
    let start = state.pos;
    let marker = state.byte(start);
    if silent || (marker != b'_' && marker != b'*') {
        return false;
    }
    let (can_open, can_close, length) = state.scan_delims(start, marker == b'*');
    for _ in 0..length {
        let t = state.push("text", "", 0);
        t.content = (marker as char).to_string();
        let token = state.tokens.len() - 1;
        state.delimiters().push(Delimiter { marker: marker as u32, length, token, end: -1, open: can_open, close: can_close, bb: None });
    }
    state.pos += length;
    true
}

fn emphasis_pp_list(state: &mut StateInline, li: usize) {
    let max = state.delim_lists[li].len() as isize;
    let mut i = max - 1;
    while i >= 0 {
        let d = &state.delim_lists[li];
        let sd = &d[i as usize];
        if (sd.marker != b'_' as u32 && sd.marker != b'*' as u32) || sd.end == -1 {
            i -= 1;
            continue;
        }
        let end = sd.end as usize;
        let ed = &d[end];
        let is_strong = i > 0
            && d[i as usize - 1].end == sd.end + 1
            && d[i as usize - 1].marker == sd.marker
            && d[i as usize - 1].token + 1 == sd.token
            && d[end + 1].token == ed.token + 1;
        let ch = (sd.marker as u8 as char).to_string();
        let (st, et) = (sd.token, ed.token);
        let (prev_tok, next_tok) = if is_strong { (d[i as usize - 1].token, d[end + 1].token) } else { (0, 0) };
        let t = &mut state.tokens[st];
        t.ttype = if is_strong { "strong_open" } else { "em_open" }.into();
        t.tag = if is_strong { "strong" } else { "em" }.into();
        t.nesting = 1;
        t.markup = if is_strong { ch.repeat(2) } else { ch.clone() };
        t.content.clear();
        let t = &mut state.tokens[et];
        t.ttype = if is_strong { "strong_close" } else { "em_close" }.into();
        t.tag = if is_strong { "strong" } else { "em" }.into();
        t.nesting = -1;
        t.markup = if is_strong { ch.repeat(2) } else { ch };
        t.content.clear();
        if is_strong {
            state.tokens[prev_tok].content.clear();
            state.tokens[next_tok].content.clear();
            i -= 1;
        }
        i -= 1;
    }
}

pub fn emphasis_post_process(state: &mut StateInline) {
    for li in state.all_delim_lists() {
        emphasis_pp_list(state, li);
    }
}

pub fn link(state: &mut StateInline, silent: bool) -> bool {
    state.env.budget.silent_depth += u32::from(silent);
    let matched = link_rule(state, silent);
    state.env.budget.silent_depth -= u32::from(silent);
    matched
}

fn link_rule(state: &mut StateInline, silent: bool) -> bool {
    let mut href = String::new();
    let mut title = String::new();
    let mut parse_reference = true;
    if state.byte(state.pos) != b'[' {
        return false;
    }
    let old_pos = state.pos;
    let max = state.pos_max;
    let label_start = state.pos + 1;
    let label_end = parse_link_label(state, state.pos, true);
    if label_end < 0 {
        return false;
    }
    let label_end = label_end as usize;
    let mut pos = label_end + 1;
    let is_ws = |c: u8| c == b' ' || c == b'\t' || c == b'\n';
    if pos < max && state.byte(pos) == b'(' {
        parse_reference = false;
        pos += 1;
        while pos < max && is_ws(state.byte(pos)) {
            pos += 1;
        }
        if pos >= max {
            return false;
        }
        let res = parse_link_destination(state.src, pos, state.pos_max);
        if res.ok {
            href = state.md.normalize_link(&res.s);
            if state.md.validate_link(&href) {
                pos = res.pos;
            } else {
                href.clear();
            }
            let start = pos;
            while pos < max && is_ws(state.byte(pos)) {
                pos += 1;
            }
            let res = parse_link_title(state.src, pos, state.pos_max, None);
            if pos < max && start != pos && res.ok {
                title = res.s;
                pos = res.pos;
                while pos < max && is_ws(state.byte(pos)) {
                    pos += 1;
                }
            }
        }
        if pos >= max || state.byte(pos) != b')' {
            parse_reference = true;
        }
        pos += 1;
    }
    let mut label: Option<String> = None;
    if parse_reference {
        if state.env.references.is_empty() {
            return false;
        }
        if pos < max && state.byte(pos) == b'[' {
            let start = pos + 1;
            let p = parse_link_label(state, pos, false);
            if p >= 0 {
                let p = p as usize;
                label = Some(state.src[start..p].to_string());
                pos = p + 1;
            } else {
                pos = label_end + 1;
            }
        } else {
            pos = label_end + 1;
        }
        let l = match &label {
            Some(l) if !l.is_empty() => l.clone(),
            _ => state.src[label_start..label_end].to_string(),
        };
        let l = normalize_reference(&l);
        let Some((h, t)) = state.env.reference(&l) else {
            state.pos = old_pos;
            return false;
        };
        href = h;
        title = t;
    }
    if !silent {
        state.pos = label_start;
        state.pos_max = label_end;
        let t = state.push("link_open", "a", 1);
        t.attrs.push(("href".into(), href));
        if !title.is_empty() {
            t.attrs.push(("title".into(), title));
        }
        state.link_level += 1;
        tokenize(state);
        state.link_level -= 1;
        state.push("link_close", "a", -1);
    }
    state.pos = pos;
    state.pos_max = max;
    true
}

pub fn image(state: &mut StateInline, silent: bool) -> bool {
    if silent {
        state.env.budget.silent_depth += 1;
        let matched = image_rule(state, silent);
        state.env.budget.silent_depth -= 1;
        return matched;
    }
    let outer = std::mem::replace(&mut state.env.budget.in_image_rule, true);
    let matched = image_rule(state, silent);
    state.env.budget.in_image_rule = outer;
    matched
}

fn image_rule(state: &mut StateInline, silent: bool) -> bool {
    let mut href = String::new();
    let title;
    let old_pos = state.pos;
    let max = state.pos_max;
    if state.byte(state.pos) != b'!' || state.byte(state.pos + 1) != b'[' {
        return false;
    }
    let label_start = state.pos + 2;
    let label_end = parse_link_label(state, state.pos + 1, false);
    if label_end < 0 {
        return false;
    }
    let label_end = label_end as usize;
    let mut pos = label_end + 1;
    let is_ws = |c: u8| c == b' ' || c == b'\t' || c == b'\n';
    if pos < max && state.byte(pos) == b'(' {
        pos += 1;
        while pos < max && is_ws(state.byte(pos)) {
            pos += 1;
        }
        if pos >= max {
            return false;
        }
        let res = parse_link_destination(state.src, pos, state.pos_max);
        if res.ok {
            href = state.md.normalize_link(&res.s);
            if state.md.validate_link(&href) {
                pos = res.pos;
            } else {
                href.clear();
            }
        }
        let start = pos;
        while pos < max && is_ws(state.byte(pos)) {
            pos += 1;
        }
        let res = parse_link_title(state.src, pos, state.pos_max, None);
        if pos < max && start != pos && res.ok {
            title = res.s;
            pos = res.pos;
            while pos < max && is_ws(state.byte(pos)) {
                pos += 1;
            }
        } else {
            title = String::new();
        }
        if pos >= max || state.byte(pos) != b')' {
            state.pos = old_pos;
            return false;
        }
        pos += 1;
    } else {
        if state.env.references.is_empty() {
            return false;
        }
        let mut label: Option<String> = None;
        if pos < max && state.byte(pos) == b'[' {
            let start = pos + 1;
            let p = parse_link_label(state, pos, false);
            if p >= 0 {
                label = Some(state.src[start..p as usize].to_string());
                pos = p as usize + 1;
            } else {
                pos = label_end + 1;
            }
        } else {
            pos = label_end + 1;
        }
        let l = match &label {
            Some(l) if !l.is_empty() => l.clone(),
            _ => state.src[label_start..label_end].to_string(),
        };
        let l = normalize_reference(&l);
        let Some((h, t)) = state.env.reference(&l) else {
            state.pos = old_pos;
            return false;
        };
        href = h;
        title = t;
    }
    if !silent {
        let content = state.src[label_start..label_end].to_string();
        let mut children = Vec::new();
        parse(&content, state.md, state.env, &mut children);
        let t = state.push("image", "img", 0);
        t.attrs = vec![("src".into(), href), ("alt".into(), String::new())];
        t.children = Some(children);
        t.content = content;
        if !title.is_empty() {
            t.attrs.push(("title".into(), title));
        }
    }
    state.pos = pos;
    state.pos_max = max;
    true
}

fn is_autolink(url: &str) -> bool {
    // ^([a-zA-Z][a-zA-Z0-9+.-]{1,31}):([^<>\x00-\x20]*)$
    let b = url.as_bytes();
    let Some(colon) = url.find(':') else { return false };
    if !(2..=32).contains(&colon) || !b[0].is_ascii_alphabetic() {
        return false;
    }
    if !b[1..colon].iter().all(|&c| c.is_ascii_alphanumeric() || c == b'+' || c == b'.' || c == b'-') {
        return false;
    }
    b[colon + 1..].iter().all(|&c| c != b'<' && c != b'>' && c > 0x20)
}

fn is_email(url: &str) -> bool {
    let Some(at) = url.find('@') else { return false };
    let (name, host) = (&url[..at], &url[at + 1..]);
    if name.is_empty() || !name.bytes().all(|c| c.is_ascii_alphanumeric() || b".!#$%&'*+/=?^_`{|}~-".contains(&c)) {
        return false;
    }
    if host.is_empty() {
        return false;
    }
    host.split('.').all(|l| {
        let lb = l.as_bytes();
        !lb.is_empty()
            && lb.len() <= 63
            && lb[0].is_ascii_alphanumeric()
            && lb[lb.len() - 1].is_ascii_alphanumeric()
            && lb.iter().all(|&c| c.is_ascii_alphanumeric() || c == b'-')
    })
}

pub fn autolink(state: &mut StateInline, silent: bool) -> bool {
    let mut pos = state.pos;
    if state.byte(pos) != b'<' {
        return false;
    }
    let start = state.pos;
    let max = state.pos_max;
    loop {
        pos += 1;
        if pos >= max {
            return false;
        }
        let ch = state.byte(pos);
        if ch == b'<' {
            return false;
        }
        if ch == b'>' {
            break;
        }
    }
    let url = state.src[start + 1..pos].to_string();
    let full = if is_autolink(&url) {
        state.md.normalize_link(&url)
    } else if is_email(&url) {
        state.md.normalize_link(&format!("mailto:{url}"))
    } else {
        return false;
    };
    if !state.md.validate_link(&full) {
        return false;
    }
    if !silent {
        let t = state.push("link_open", "a", 1);
        t.attrs = vec![("href".into(), full)];
        t.markup = "autolink".into();
        t.info = "auto".into();
        let text = state.md.normalize_link_text(&url);
        state.push("text", "", 0).content = text;
        let t = state.push("link_close", "a", -1);
        t.markup = "autolink".into();
        t.info = "auto".into();
    }
    state.pos += url.len() + 2;
    true
}

pub fn is_link_open(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() >= 3 && b[0] == b'<' && (b[1] | 32) == b'a' && (b[2] == b'>' || is_js_space_byte_or_char(&s[2..]))
}

fn is_js_space_byte_or_char(s: &str) -> bool {
    s.chars().next().map(is_js_space).unwrap_or(false)
}

pub fn is_link_close(s: &str) -> bool {
    // ^<\/a\s*>
    let b = s.as_bytes();
    if b.len() < 4 || b[0] != b'<' || b[1] != b'/' || (b[2] | 32) != b'a' {
        return false;
    }
    let rest = s[3..].trim_start_matches(is_js_space);
    rest.starts_with('>')
}

fn scan_special(state: &mut StateInline, pos: usize) -> isize {
    let src = state.src;
    let b = src.as_bytes();
    let (start, term) = if src[pos..].starts_with("<!--") {
        if src[pos + 4..].starts_with('>') {
            return pos as isize + 5;
        }
        if src[pos + 4..].starts_with("->") {
            return pos as isize + 6;
        }
        (pos + 4, "-->")
    } else if src[pos..].starts_with("<![CDATA[") {
        (pos + 9, "]]>")
    } else if b.get(pos + 1) == Some(&b'?') {
        (pos + 2, "?>")
    } else if b.get(pos + 2).map(|c| c.is_ascii_alphabetic()).unwrap_or(false) {
        (pos + 3, ">")
    } else {
        return -1;
    };
    if state.skip_html_special {
        return -1;
    }
    match src.get(start..).and_then(|s| s.find(term)) {
        Some(i) => (start + i + term.len()) as isize,
        None => {
            state.skip_html_special = true;
            -1
        }
    }
}

pub fn html_inline(state: &mut StateInline, silent: bool) -> bool {
    if !state.md.options.html {
        return false;
    }
    let max = state.pos_max;
    let pos = state.pos;
    if state.byte(pos) != b'<' || pos + 2 >= max {
        return false;
    }
    let ch = state.byte(pos + 1);
    let end = if ch == b'!' || ch == b'?' {
        scan_special(state, pos)
    } else if ch == b'/' || ch.is_ascii_alphabetic() {
        match HTML_OPEN_CLOSE_TAG_RE.find(&state.src[pos..]) {
            Some(m) => (pos + m.end()) as isize,
            None => -1,
        }
    } else {
        return false;
    };
    if end < 0 {
        return false;
    }
    let end = end as usize;
    if !silent {
        let content = state.src[pos..end].to_string();
        let open = is_link_open(&content);
        let close = is_link_close(&content);
        state.push("html_inline", "", 0).content = content;
        if open {
            state.link_level += 1;
        }
        if close {
            state.link_level -= 1;
        }
    }
    state.pos = end;
    true
}

pub fn entity(state: &mut StateInline, silent: bool) -> bool {
    let pos = state.pos;
    let max = state.pos_max;
    if state.byte(pos) != b'&' || pos + 1 >= max {
        return false;
    }
    let b = state.src.as_bytes();
    if b[pos + 1] == b'#' {
        // ^&#((?:x[a-f0-9]{1,6}|[0-9]{1,7}));  /i
        let s = pos + 2;
        let (hex, ds) = if b.get(s).map(|c| c | 32) == Some(b'x') { (true, s + 1) } else { (false, s) };
        let mut e = ds;
        while e < b.len() && (if hex { b[e].is_ascii_hexdigit() } else { b[e].is_ascii_digit() }) {
            e += 1;
        }
        let n = e - ds;
        let ok = if hex { (1..=6).contains(&n) } else { (1..=7).contains(&n) };
        if ok && b.get(e) == Some(&b';') {
            if !silent {
                let digits = &state.src[ds..e];
                let code = if hex { u32::from_str_radix(digits, 16).unwrap() } else { digits.parse::<u32>().unwrap() };
                let content = if is_valid_entity_code(code) { from_code_point(code) } else { '\u{FFFD}' }.to_string();
                let markup = state.src[pos..=e].to_string();
                let t = state.push("text_special", "", 0);
                t.content = content;
                t.markup = markup;
                t.info = "entity".into();
            }
            state.pos = e + 1;
            return true;
        }
    } else {
        // ^&([a-z][a-z0-9]{1,31});  /i
        let s = pos + 1;
        if b[s].is_ascii_alphabetic() {
            let mut e = s + 1;
            while e < b.len() && b[e].is_ascii_alphanumeric() && e - s <= 32 {
                e += 1;
            }
            let n = e - s - 1;
            if (1..=31).contains(&n) && b.get(e) == Some(&b';') {
                if let Some(dec) = lookup_entity(&state.src[s..e]) {
                    if !silent {
                        let markup = state.src[pos..=e].to_string();
                        let t = state.push("text_special", "", 0);
                        t.content = dec.to_string();
                        t.markup = markup;
                        t.info = "entity".into();
                    }
                    state.pos = e + 1;
                    return true;
                }
            }
        }
    }
    false
}

fn process_delimiters(d: &mut [Delimiter]) {
    let max = d.len();
    if max == 0 {
        return;
    }
    let mut openers_bottom: HashMap<u32, [isize; 6]> = HashMap::new();
    let mut header_idx = 0usize;
    let mut last_token_idx: isize = -2;
    let mut jumps: Vec<isize> = Vec::with_capacity(max);
    for closer_idx in 0..max {
        jumps.push(0);
        if d[header_idx].marker != d[closer_idx].marker || last_token_idx != d[closer_idx].token as isize - 1 {
            header_idx = closer_idx;
        }
        last_token_idx = d[closer_idx].token as isize;
        if !d[closer_idx].close {
            continue;
        }
        let marker = d[closer_idx].marker;
        let ob = openers_bottom.entry(marker).or_insert([-1; 6]);
        let ci = (if d[closer_idx].open { 3 } else { 0 }) + d[closer_idx].length % 3;
        let min_opener_idx = ob[ci];
        let mut opener_idx = header_idx as isize - jumps[header_idx] - 1;
        let mut new_min = opener_idx;
        while opener_idx > min_opener_idx {
            let oi = opener_idx as usize;
            if d[oi].marker == marker && d[oi].open && d[oi].end < 0 {
                let mut is_odd = false;
                if (d[oi].close || d[closer_idx].open)
                    && (d[oi].length + d[closer_idx].length).is_multiple_of(3)
                    && (!d[oi].length.is_multiple_of(3) || !d[closer_idx].length.is_multiple_of(3))
                {
                    is_odd = true;
                }
                if !is_odd {
                    let last_jump = if oi > 0 && !d[oi - 1].open { jumps[oi - 1] + 1 } else { 0 };
                    jumps[closer_idx] = closer_idx as isize - opener_idx + last_jump;
                    jumps[oi] = last_jump;
                    d[closer_idx].open = false;
                    d[oi].end = closer_idx as isize;
                    d[oi].close = false;
                    new_min = -1;
                    last_token_idx = -2;
                    break;
                }
            }
            opener_idx -= jumps[oi] + 1;
        }
        if new_min != -1 {
            let ci = (if d[closer_idx].open { 3 } else { 0 }) + d[closer_idx].length % 3;
            openers_bottom.get_mut(&marker).unwrap()[ci] = new_min;
        }
    }
}

pub fn balance_pairs(state: &mut StateInline) {
    for li in state.all_delim_lists() {
        process_delimiters(&mut state.delim_lists[li]);
    }
}

pub fn fragments_join(state: &mut StateInline) {
    let mut level = 0;
    let tokens = &mut *state.tokens;
    let max = tokens.len();
    let mut last = 0;
    for curr in 0..max {
        if tokens[curr].nesting < 0 {
            level -= 1;
        }
        tokens[curr].level = level;
        if tokens[curr].nesting > 0 {
            level += 1;
        }
        if tokens[curr].is("text") && curr + 1 < max && tokens[curr + 1].is("text") {
            super::core::join_into_next(tokens, curr);
        } else {
            if curr != last {
                tokens.swap(last, curr);
            }
            last += 1;
        }
    }
    tokens.truncate(last);
}
