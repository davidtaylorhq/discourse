use super::token::Token;
use super::utils::*;
use super::{Env, MarkdownIt};
use regex::Regex;
use std::sync::LazyLock;

pub type BlockRule = fn(&mut StateBlock, usize, usize, bool) -> bool;

/// Per-tokenize cache used by the Discourse bbcode block rule.
pub struct BbCloseCache {
    pub from_line: usize,
    pub end_line: usize,
    pub matches: std::collections::HashMap<usize, (String, usize, usize)>, // open line -> (tag, close line, length)
}

pub struct StateBlock<'a> {
    pub src: &'a str,
    pub md: &'a MarkdownIt,
    pub env: &'a mut Env,
    pub tokens: &'a mut Vec<Token>,
    pub b_marks: Vec<usize>,
    pub e_marks: Vec<usize>,
    pub t_shift: Vec<usize>,
    pub s_count: Vec<i32>,
    pub bs_count: Vec<i32>,
    pub blk_indent: i32,
    pub line: usize,
    pub line_max: usize,
    pub tight: bool,
    pub list_indent: i32,
    pub parent_type: &'static str,
    pub level: i32,
    depth: u32,
    pub bbcode_cache: Option<BbCloseCache>,
    /// How many of the first tokens have been counted, and the count, by the kind that extensions track.
    pub token_counts: std::collections::HashMap<String, (usize, u32)>,
}

impl<'a> StateBlock<'a> {
    pub fn new(src: &'a str, md: &'a MarkdownIt, env: &'a mut Env, tokens: &'a mut Vec<Token>) -> Self {
        let mut s = StateBlock {
            src,
            md,
            env,
            tokens,
            b_marks: Vec::new(),
            e_marks: Vec::new(),
            t_shift: Vec::new(),
            s_count: Vec::new(),
            bs_count: Vec::new(),
            blk_indent: 0,
            line: 0,
            line_max: 0,
            tight: false,
            list_indent: -1,
            parent_type: "root",
            level: 0,
            depth: 0,
            bbcode_cache: None,
            token_counts: Default::default(),
        };
        let b = src.as_bytes();
        let len = b.len();
        let (mut start, mut indent, mut offset, mut indent_found) = (0usize, 0usize, 0i32, false);
        let mut pos = 0;
        while pos < len {
            let ch = b[pos];
            if !indent_found {
                if ch == b' ' || ch == b'\t' {
                    indent += 1;
                    if ch == b'\t' {
                        offset += 4 - offset % 4;
                    } else {
                        offset += 1;
                    }
                    pos += 1;
                    continue;
                } else {
                    indent_found = true;
                }
            }
            if ch == b'\n' || pos == len - 1 {
                if ch != b'\n' {
                    pos += 1;
                }
                s.b_marks.push(start);
                s.e_marks.push(pos);
                s.t_shift.push(indent);
                s.s_count.push(offset);
                s.bs_count.push(0);
                indent_found = false;
                indent = 0;
                offset = 0;
                start = pos + 1;
            }
            pos += 1;
        }
        s.b_marks.push(len);
        s.e_marks.push(len);
        s.t_shift.push(0);
        s.s_count.push(0);
        s.bs_count.push(0);
        s.line_max = s.b_marks.len() - 1;
        s
    }

    #[inline]
    pub fn byte(&self, pos: usize) -> u8 {
        *self.src.as_bytes().get(pos).unwrap_or(&0)
    }

    pub fn push(&mut self, ttype: &'static str, tag: &'static str, nesting: i8) -> &mut Token {
        let mut t = Token::new(ttype, tag, nesting);
        t.block = true;
        if nesting < 0 {
            self.level -= 1;
        }
        t.level = self.level;
        if nesting > 0 {
            self.level += 1;
        }
        self.tokens.push(t);
        self.tokens.last_mut().unwrap()
    }

    pub fn push_token(&mut self, mut t: Token) -> &mut Token {
        t.block = true;
        if t.nesting < 0 {
            self.level -= 1;
        }
        t.level = self.level;
        if t.nesting > 0 {
            self.level += 1;
        }
        self.tokens.push(t);
        self.tokens.last_mut().unwrap()
    }

    pub fn is_empty(&self, line: usize) -> bool {
        self.b_marks[line] + self.t_shift[line] >= self.e_marks[line]
    }

    pub fn skip_empty_lines(&self, mut from: usize) -> usize {
        while from < self.line_max {
            if self.b_marks[from] + self.t_shift[from] < self.e_marks[from] {
                break;
            }
            from += 1;
        }
        from
    }

    pub fn skip_spaces(&self, mut pos: usize) -> usize {
        let b = self.src.as_bytes();
        while pos < b.len() && (b[pos] == b' ' || b[pos] == b'\t') {
            pos += 1;
        }
        pos
    }

    pub fn skip_spaces_back(&self, mut pos: usize, min: usize) -> usize {
        if pos <= min {
            return pos;
        }
        let b = self.src.as_bytes();
        while pos > min {
            pos -= 1;
            if !(b[pos] == b' ' || b[pos] == b'\t') {
                return pos + 1;
            }
        }
        pos
    }

    pub fn skip_chars(&self, mut pos: usize, code: u8) -> usize {
        let b = self.src.as_bytes();
        while pos < b.len() && b[pos] == code {
            pos += 1;
        }
        pos
    }

    pub fn skip_chars_back(&self, mut pos: usize, code: u8, min: usize) -> usize {
        if pos <= min {
            return pos;
        }
        let b = self.src.as_bytes();
        while pos > min {
            pos -= 1;
            if b[pos] != code {
                return pos + 1;
            }
        }
        pos
    }

    pub fn get_lines(&self, begin: usize, end: usize, indent: i32, keep_last_lf: bool) -> String {
        if begin >= end {
            return String::new();
        }
        let b = self.src.as_bytes();
        let mut out = String::new();
        for line in begin..end {
            let mut line_indent: i32 = 0;
            let line_start = self.b_marks[line];
            let mut first = line_start;
            let last = if line + 1 < end || keep_last_lf { (self.e_marks[line] + 1).min(b.len()) } else { self.e_marks[line] };
            while first < last && line_indent < indent {
                let ch = b[first];
                if ch == b' ' || ch == b'\t' {
                    if ch == b'\t' {
                        line_indent += 4 - (line_indent + self.bs_count[line]) % 4;
                    } else {
                        line_indent += 1;
                    }
                } else if first - line_start < self.t_shift[line] {
                    line_indent += 1;
                } else {
                    break;
                }
                first += 1;
            }
            if line_indent > indent {
                for _ in 0..(line_indent - indent) {
                    out.push(' ');
                }
            }
            // `first` may sit inside a multi-byte character only if t_shift does,
            // which never happens: shifts cover ASCII markers and spaces.
            out.push_str(&self.src[first..last]);
            if keep_last_lf && last == b.len() && self.e_marks[line] + 1 > b.len() {
                // JS slice past the end yields nothing extra.
            }
        }
        out
    }

    #[inline]
    pub fn call(&mut self, r: super::ruler::Rule<BlockRule>, line: usize, end_line: usize, silent: bool) -> bool {
        match r {
            super::ruler::Rule::Native(f) => f(self, line, end_line, silent),
            super::ruler::Rule::Ext(i) => crate::ext::run_block(self, i, line, end_line, silent),
        }
    }

    pub fn tokenize(&mut self, start_line: usize, end_line: usize) {
        // Discourse scopes the bbcode close-tag cache to one tokenize call.
        let parent_cache = self.bbcode_cache.take();
        self.depth += 1;
        assert!(self.depth <= self.md.options.max_depth, "blocks are nested too deeply");
        self.tokenize_inner(start_line, end_line);
        self.depth -= 1;
        self.bbcode_cache = parent_cache;
    }

    fn tokenize_inner(&mut self, start_line: usize, end_line: usize) {
        let md = self.md;
        let rules = md.block_rules.get_rules("");
        let max_nesting = md.options.max_nesting;
        let mut line = start_line;
        let mut has_empty_lines = false;
        while line < end_line {
            line = self.skip_empty_lines(line);
            self.line = line;
            if line >= end_line {
                break;
            }
            if self.s_count[line] < self.blk_indent {
                break;
            }
            if self.level >= max_nesting {
                self.line = end_line;
                break;
            }
            let prev_line = self.line;
            let mut ok = false;
            for r in rules {
                ok = self.call(*r, line, end_line, false);
                if ok {
                    assert!(prev_line < self.line, "block rule didn't increment state.line");
                    break;
                }
            }
            assert!(ok, "none of the block rules matched");
            self.tight = !has_empty_lines;
            if self.is_empty(self.line - 1) {
                has_empty_lines = true;
            }
            line = self.line;
            if line < end_line && self.is_empty(line) {
                has_empty_lines = true;
                line += 1;
                self.line = line;
            }
        }
    }

    pub fn terminates(&mut self, chain: &str, line: usize, end_line: usize) -> bool {
        let rules = self.md.block_rules.get_rules(chain);
        for r in rules {
            if self.call(*r, line, end_line, true) {
                return true;
            }
        }
        false
    }
}

pub fn parse(src: &str, md: &MarkdownIt, env: &mut Env, tokens: &mut Vec<Token>) {
    if src.is_empty() {
        return;
    }
    let mut state = StateBlock::new(src, md, env, tokens);
    let (l, m) = (state.line, state.line_max);
    state.tokenize(l, m);
}

// ---------------------------------------------------------------- table

const MAX_AUTOCOMPLETED_CELLS: i64 = 65536;

fn get_line<'s>(state: &StateBlock<'s>, line: usize) -> &'s str {
    let pos = state.b_marks[line] + state.t_shift[line];
    let max = state.e_marks[line];
    &state.src[pos..max]
}

fn escaped_split(s: &str) -> Vec<String> {
    let b = s.as_bytes();
    let mut result = Vec::new();
    let mut pos = 0;
    let mut is_escaped = false;
    let mut last_pos = 0;
    let mut current = String::new();
    while pos < b.len() {
        let ch = b[pos];
        if ch == b'|' {
            if !is_escaped {
                current.push_str(&s[last_pos..pos]);
                result.push(std::mem::take(&mut current));
                last_pos = pos + 1;
            } else {
                current.push_str(&s[last_pos..pos - 1]);
                last_pos = pos;
            }
        }
        is_escaped = ch == b'\\';
        pos += 1;
    }
    current.push_str(&s[last_pos..]);
    result.push(current);
    result
}

pub fn table(state: &mut StateBlock, start_line: usize, end_line: usize, silent: bool) -> bool {
    if start_line + 2 > end_line {
        return false;
    }
    let mut next_line = start_line + 1;
    if state.s_count[next_line] < state.blk_indent {
        return false;
    }
    if state.s_count[next_line] - state.blk_indent >= 4 {
        return false;
    }
    let mut pos = state.b_marks[next_line] + state.t_shift[next_line];
    if pos >= state.e_marks[next_line] {
        return false;
    }
    let first_ch = state.byte(pos);
    pos += 1;
    if first_ch != b'|' && first_ch != b'-' && first_ch != b':' {
        return false;
    }
    if pos >= state.e_marks[next_line] {
        return false;
    }
    let second_ch = state.byte(pos);
    pos += 1;
    let is_sp = |c: u8| c == b' ' || c == b'\t';
    if second_ch != b'|' && second_ch != b'-' && second_ch != b':' && !is_sp(second_ch) {
        return false;
    }
    if first_ch == b'-' && is_sp(second_ch) {
        return false;
    }
    while pos < state.e_marks[next_line] {
        let ch = state.byte(pos);
        if ch != b'|' && ch != b'-' && ch != b':' && !is_sp(ch) {
            return false;
        }
        pos += 1;
    }
    let line_text = get_line(state, start_line + 1);
    let columns: Vec<&str> = line_text.split('|').collect();
    let mut aligns: Vec<&'static str> = Vec::new();
    for (i, c) in columns.iter().enumerate() {
        let t = js_trim(c);
        if t.is_empty() {
            if i == 0 || i == columns.len() - 1 {
                continue;
            } else {
                return false;
            }
        }
        // /^:?-+:?$/
        let tb = t.as_bytes();
        let mut a = 0;
        let mut z = tb.len();
        if tb[a] == b':' {
            a += 1;
        }
        if z > a && tb[z - 1] == b':' {
            z -= 1;
        }
        if a >= z || !tb[a..z].iter().all(|&c| c == b'-') {
            return false;
        }
        if tb[tb.len() - 1] == b':' {
            aligns.push(if tb[0] == b':' { "center" } else { "right" });
        } else if tb[0] == b':' {
            aligns.push("left");
        } else {
            aligns.push("");
        }
    }
    let line_text = js_trim(get_line(state, start_line));
    if !line_text.contains('|') {
        return false;
    }
    if state.s_count[start_line] - state.blk_indent >= 4 {
        return false;
    }
    let mut columns = escaped_split(line_text);
    if !columns.is_empty() && columns[0].is_empty() {
        columns.remove(0);
    }
    if !columns.is_empty() && columns[columns.len() - 1].is_empty() {
        columns.pop();
    }
    let column_count = columns.len();
    if column_count == 0 || column_count != aligns.len() {
        return false;
    }
    if silent {
        return true;
    }
    let old_parent_type = state.parent_type;
    state.parent_type = "table";
    let table_open_idx = state.tokens.len();
    state.push("table_open", "table", 1).map = Some([start_line, 0]);
    state.push("thead_open", "thead", 1).map = Some([start_line, start_line + 1]);
    state.push("tr_open", "tr", 1).map = Some([start_line, start_line + 1]);
    for (i, col) in columns.iter().enumerate() {
        let t = state.push("th_open", "th", 1);
        if !aligns[i].is_empty() {
            t.attrs = vec![("style".into(), format!("text-align:{}", aligns[i]))];
        }
        let t = state.push("inline", "", 0);
        t.content = js_trim(col).to_string();
        t.children = Some(Vec::new());
        state.push("th_close", "th", -1);
    }
    state.push("tr_close", "tr", -1);
    state.push("thead_close", "thead", -1);
    let mut tbody_idx: Option<usize> = None;
    let mut autocompleted: i64 = 0;
    next_line = start_line + 2;
    while next_line < end_line {
        if state.s_count[next_line] < state.blk_indent {
            break;
        }
        if state.terminates("blockquote", next_line, end_line) {
            break;
        }
        let lt = js_trim(get_line(state, next_line));
        if lt.is_empty() {
            break;
        }
        if state.s_count[next_line] - state.blk_indent >= 4 {
            break;
        }
        let mut cols = escaped_split(lt);
        if !cols.is_empty() && cols[0].is_empty() {
            cols.remove(0);
        }
        if !cols.is_empty() && cols[cols.len() - 1].is_empty() {
            cols.pop();
        }
        autocompleted += column_count as i64 - cols.len() as i64;
        if autocompleted > MAX_AUTOCOMPLETED_CELLS {
            break;
        }
        if next_line == start_line + 2 {
            tbody_idx = Some(state.tokens.len());
            state.push("tbody_open", "tbody", 1).map = Some([start_line + 2, 0]);
        }
        state.push("tr_open", "tr", 1).map = Some([next_line, next_line + 1]);
        for i in 0..column_count {
            let t = state.push("td_open", "td", 1);
            if !aligns[i].is_empty() {
                t.attrs = vec![("style".into(), format!("text-align:{}", aligns[i]))];
            }
            let t = state.push("inline", "", 0);
            t.content = cols.get(i).map(|c| js_trim(c).to_string()).unwrap_or_default();
            t.children = Some(Vec::new());
            state.push("td_close", "td", -1);
        }
        state.push("tr_close", "tr", -1);
        next_line += 1;
    }
    if let Some(ti) = tbody_idx {
        state.push("tbody_close", "tbody", -1);
        state.tokens[ti].map = Some([start_line + 2, next_line]);
    }
    state.push("table_close", "table", -1);
    state.tokens[table_open_idx].map = Some([start_line, next_line]);
    state.parent_type = old_parent_type;
    state.line = next_line;
    true
}

// ---------------------------------------------------------------- code

pub fn code(state: &mut StateBlock, start_line: usize, end_line: usize, _silent: bool) -> bool {
    if state.s_count[start_line] - state.blk_indent < 4 {
        return false;
    }
    let mut next_line = start_line + 1;
    let mut last = next_line;
    while next_line < end_line {
        if state.is_empty(next_line) {
            next_line += 1;
            continue;
        }
        if state.s_count[next_line] - state.blk_indent >= 4 {
            next_line += 1;
            last = next_line;
            continue;
        }
        break;
    }
    state.line = last;
    let content = state.get_lines(start_line, last, 4 + state.blk_indent, false) + "\n";
    let line = state.line;
    let t = state.push("code_block", "code", 0);
    t.content = content;
    t.map = Some([start_line, line]);
    true
}

// ---------------------------------------------------------------- fence

pub fn fence(state: &mut StateBlock, start_line: usize, end_line: usize, silent: bool) -> bool {
    let mut pos = state.b_marks[start_line] + state.t_shift[start_line];
    let mut max = state.e_marks[start_line];
    if state.s_count[start_line] - state.blk_indent >= 4 {
        return false;
    }
    if pos + 3 > max {
        return false;
    }
    let marker = state.byte(pos);
    if marker != b'~' && marker != b'`' {
        return false;
    }
    let mut mem = pos;
    pos = state.skip_chars(pos, marker);
    let mut len = pos - mem;
    if len < 3 {
        return false;
    }
    let markup = state.src[mem..pos].to_string();
    let params = state.src[pos..max].to_string();
    if marker == b'`' && params.contains('`') {
        return false;
    }
    if silent {
        return true;
    }
    let mut next_line = start_line;
    let mut have_end_marker = false;
    loop {
        next_line += 1;
        if next_line >= end_line {
            break;
        }
        pos = state.b_marks[next_line] + state.t_shift[next_line];
        mem = pos;
        max = state.e_marks[next_line];
        if pos < max && state.s_count[next_line] < state.blk_indent {
            break;
        }
        if state.byte(pos) != marker {
            continue;
        }
        if state.s_count[next_line] - state.blk_indent >= 4 {
            continue;
        }
        pos = state.skip_chars(pos, marker);
        if pos - mem < len {
            continue;
        }
        pos = state.skip_spaces(pos);
        if pos < max {
            continue;
        }
        have_end_marker = true;
        break;
    }
    len = state.s_count[start_line] as usize;
    state.line = next_line + if have_end_marker { 1 } else { 0 };
    let content = state.get_lines(start_line + 1, next_line, len as i32, true);
    let line = state.line;
    let t = state.push("fence", "code", 0);
    t.info = params;
    t.content = content;
    t.markup = markup;
    t.map = Some([start_line, line]);
    true
}

// ---------------------------------------------------------------- blockquote

pub fn blockquote(state: &mut StateBlock, start_line: usize, end_line: usize, silent: bool) -> bool {
    let mut pos = state.b_marks[start_line] + state.t_shift[start_line];
    let mut max;
    let old_line_max = state.line_max;
    if state.s_count[start_line] - state.blk_indent >= 4 {
        return false;
    }
    if state.byte(pos) != b'>' {
        return false;
    }
    if silent {
        return true;
    }
    let mut old_b_marks = Vec::new();
    let mut old_bs_count = Vec::new();
    let mut old_s_count = Vec::new();
    let mut old_t_shift = Vec::new();
    let old_parent_type = state.parent_type;
    state.parent_type = "blockquote";
    let mut last_line_empty = false;
    let mut next_line = start_line;
    while next_line < end_line {
        let is_outdented = state.s_count[next_line] < state.blk_indent;
        pos = state.b_marks[next_line] + state.t_shift[next_line];
        max = state.e_marks[next_line];
        if pos >= max {
            break;
        }
        let c = state.byte(pos);
        pos += 1;
        if c == b'>' && !is_outdented {
            let mut initial = state.s_count[next_line] + 1;
            let space_after_marker;
            let adjust_tab;
            if state.byte(pos) == b' ' {
                pos += 1;
                initial += 1;
                adjust_tab = false;
                space_after_marker = true;
            } else if state.byte(pos) == b'\t' {
                space_after_marker = true;
                if (state.bs_count[next_line] + initial) % 4 == 3 {
                    pos += 1;
                    initial += 1;
                    adjust_tab = false;
                } else {
                    adjust_tab = true;
                }
            } else {
                space_after_marker = false;
                adjust_tab = false;
            }
            let mut offset = initial;
            old_b_marks.push(state.b_marks[next_line]);
            state.b_marks[next_line] = pos;
            while pos < max {
                let ch = state.byte(pos);
                if ch == b' ' || ch == b'\t' {
                    if ch == b'\t' {
                        offset += 4 - (offset + state.bs_count[next_line] + if adjust_tab { 1 } else { 0 }) % 4;
                    } else {
                        offset += 1;
                    }
                } else {
                    break;
                }
                pos += 1;
            }
            last_line_empty = pos >= max;
            old_bs_count.push(state.bs_count[next_line]);
            state.bs_count[next_line] = state.s_count[next_line] + 1 + if space_after_marker { 1 } else { 0 };
            old_s_count.push(state.s_count[next_line]);
            state.s_count[next_line] = offset - initial;
            old_t_shift.push(state.t_shift[next_line]);
            state.t_shift[next_line] = pos - state.b_marks[next_line];
            next_line += 1;
            continue;
        }
        if last_line_empty {
            break;
        }
        if state.terminates("blockquote", next_line, end_line) {
            state.line_max = next_line;
            if state.blk_indent != 0 {
                old_b_marks.push(state.b_marks[next_line]);
                old_bs_count.push(state.bs_count[next_line]);
                old_t_shift.push(state.t_shift[next_line]);
                old_s_count.push(state.s_count[next_line]);
                state.s_count[next_line] -= state.blk_indent;
            }
            break;
        }
        old_b_marks.push(state.b_marks[next_line]);
        old_bs_count.push(state.bs_count[next_line]);
        old_t_shift.push(state.t_shift[next_line]);
        old_s_count.push(state.s_count[next_line]);
        state.s_count[next_line] = -1;
        next_line += 1;
    }
    let old_indent = state.blk_indent;
    state.blk_indent = 0;
    let open_idx = state.tokens.len();
    let t = state.push("blockquote_open", "blockquote", 1);
    t.markup = ">".into();
    t.map = Some([start_line, 0]);
    state.tokenize(start_line, next_line);
    let t = state.push("blockquote_close", "blockquote", -1);
    t.markup = ">".into();
    state.line_max = old_line_max;
    state.parent_type = old_parent_type;
    let l = state.line;
    state.tokens[open_idx].map = Some([start_line, l]);
    for i in 0..old_t_shift.len() {
        state.b_marks[i + start_line] = old_b_marks[i];
        state.t_shift[i + start_line] = old_t_shift[i];
        state.s_count[i + start_line] = old_s_count[i];
        state.bs_count[i + start_line] = old_bs_count[i];
    }
    state.blk_indent = old_indent;
    true
}

// ---------------------------------------------------------------- hr

pub fn hr(state: &mut StateBlock, start_line: usize, _end_line: usize, silent: bool) -> bool {
    let max = state.e_marks[start_line];
    if state.s_count[start_line] - state.blk_indent >= 4 {
        return false;
    }
    let mut pos = state.b_marks[start_line] + state.t_shift[start_line];
    let marker = state.byte(pos);
    pos += 1;
    if marker != b'*' && marker != b'-' && marker != b'_' {
        return false;
    }
    let mut cnt = 1;
    while pos < max {
        let ch = state.byte(pos);
        pos += 1;
        if ch != marker && !(ch == b' ' || ch == b'\t') {
            return false;
        }
        if ch == marker {
            cnt += 1;
        }
    }
    if cnt < 3 {
        return false;
    }
    if silent {
        return true;
    }
    state.line = start_line + 1;
    let line = state.line;
    let t = state.push("hr", "hr", 0);
    t.map = Some([start_line, line]);
    t.markup = (marker as char).to_string().repeat(cnt);
    true
}

// ---------------------------------------------------------------- list

fn skip_bullet_list_marker(state: &StateBlock, start_line: usize) -> isize {
    let max = state.e_marks[start_line];
    let mut pos = state.b_marks[start_line] + state.t_shift[start_line];
    let marker = state.byte(pos);
    pos += 1;
    if marker != b'*' && marker != b'-' && marker != b'+' {
        return -1;
    }
    if pos < max {
        let c = state.byte(pos);
        if !(c == b' ' || c == b'\t') {
            return -1;
        }
    }
    pos as isize
}

fn skip_ordered_list_marker(state: &StateBlock, start_line: usize) -> isize {
    let start = state.b_marks[start_line] + state.t_shift[start_line];
    let max = state.e_marks[start_line];
    let mut pos = start;
    if pos + 1 >= max {
        return -1;
    }
    let mut ch = state.byte(pos);
    pos += 1;
    if !ch.is_ascii_digit() {
        return -1;
    }
    loop {
        if pos >= max {
            return -1;
        }
        ch = state.byte(pos);
        pos += 1;
        if ch.is_ascii_digit() {
            if pos - start >= 10 {
                return -1;
            }
            continue;
        }
        if ch == b')' || ch == b'.' {
            break;
        }
        return -1;
    }
    if pos < max {
        ch = state.byte(pos);
        if !(ch == b' ' || ch == b'\t') {
            return -1;
        }
    }
    pos as isize
}

fn mark_tight_paragraphs(state: &mut StateBlock, idx: usize) {
    let level = state.level + 2;
    let l = state.tokens.len().saturating_sub(2);
    let mut i = idx + 2;
    while i < l {
        if state.tokens[i].level == level && state.tokens[i].is("paragraph_open") {
            state.tokens[i + 2].hidden = true;
            state.tokens[i].hidden = true;
            i += 2;
        }
        i += 1;
    }
}

pub fn list(state: &mut StateBlock, start_line: usize, end_line: usize, silent: bool) -> bool {
    let mut next_line = start_line;
    let mut tight = true;
    if state.s_count[next_line] - state.blk_indent >= 4 {
        return false;
    }
    if state.list_indent >= 0 && state.s_count[next_line] - state.list_indent >= 4 && state.s_count[next_line] < state.blk_indent {
        return false;
    }
    let mut is_terminating_paragraph = false;
    if silent && state.parent_type == "paragraph" && state.s_count[next_line] >= state.blk_indent {
        is_terminating_paragraph = true;
    }
    let is_ordered;
    let mut marker_value = 0u64;
    let mut start = 0usize;
    let mut pos_after_marker = skip_ordered_list_marker(state, next_line);
    if pos_after_marker >= 0 {
        is_ordered = true;
        start = state.b_marks[next_line] + state.t_shift[next_line];
        marker_value = state.src[start..pos_after_marker as usize - 1].parse::<u64>().unwrap_or(0);
        if is_terminating_paragraph && marker_value != 1 {
            return false;
        }
    } else {
        pos_after_marker = skip_bullet_list_marker(state, next_line);
        if pos_after_marker >= 0 {
            is_ordered = false;
        } else {
            return false;
        }
    }
    if is_terminating_paragraph && state.skip_spaces(pos_after_marker as usize) >= state.e_marks[next_line] {
        return false;
    }
    if silent {
        return true;
    }
    let marker_char = state.byte(pos_after_marker as usize - 1);
    let list_tok_idx = state.tokens.len();
    {
        let t = if is_ordered {
            let t = state.push("ordered_list_open", "ol", 1);
            if marker_value != 1 {
                t.attrs = vec![("start".into(), marker_value.to_string())];
            }
            t
        } else {
            state.push("bullet_list_open", "ul", 1)
        };
        t.map = Some([next_line, 0]);
        t.markup = (marker_char as char).to_string();
    }
    let mut prev_empty_end = false;
    let old_parent_type = state.parent_type;
    state.parent_type = "list";
    while next_line < end_line {
        let mut pos = pos_after_marker as usize;
        let max = state.e_marks[next_line];
        let initial = state.s_count[next_line] + pos_after_marker as i32 - (state.b_marks[next_line] + state.t_shift[next_line]) as i32;
        let mut offset = initial;
        while pos < max {
            let ch = state.byte(pos);
            if ch == b'\t' {
                offset += 4 - (offset + state.bs_count[next_line]) % 4;
            } else if ch == b' ' {
                offset += 1;
            } else {
                break;
            }
            pos += 1;
        }
        let content_start = pos;
        let mut indent_after_marker = if content_start >= max { 1 } else { offset - initial };
        if indent_after_marker > 4 {
            indent_after_marker = 1;
        }
        let indent = initial + indent_after_marker;
        let item_idx = state.tokens.len();
        {
            let info = if is_ordered { state.src[start..pos_after_marker as usize - 1].to_string() } else { String::new() };
            let t = state.push("list_item_open", "li", 1);
            t.markup = (marker_char as char).to_string();
            t.map = Some([next_line, 0]);
            t.info = info;
        }
        let old_tight = state.tight;
        let old_t_shift = state.t_shift[next_line];
        let old_s_count = state.s_count[next_line];
        let old_list_indent = state.list_indent;
        state.list_indent = state.blk_indent;
        state.blk_indent = indent;
        state.tight = true;
        state.t_shift[next_line] = content_start - state.b_marks[next_line];
        state.s_count[next_line] = offset;
        if content_start >= max && state.is_empty(next_line + 1) {
            state.line = (state.line + 2).min(end_line);
        } else {
            state.tokenize(next_line, end_line);
        }
        if !state.tight || prev_empty_end {
            tight = false;
        }
        prev_empty_end = state.line - next_line > 1 && state.is_empty(state.line - 1);
        state.blk_indent = state.list_indent;
        state.list_indent = old_list_indent;
        state.t_shift[next_line] = old_t_shift;
        state.s_count[next_line] = old_s_count;
        state.tight = old_tight;
        let t = state.push("list_item_close", "li", -1);
        t.markup = (marker_char as char).to_string();
        next_line = state.line;
        if let Some(m) = state.tokens[item_idx].map.as_mut() {
            m[1] = next_line;
        }
        if next_line >= end_line {
            break;
        }
        if state.s_count[next_line] < state.blk_indent {
            break;
        }
        if state.s_count[next_line] - state.blk_indent >= 4 {
            break;
        }
        if state.terminates("list", next_line, end_line) {
            break;
        }
        if is_ordered {
            pos_after_marker = skip_ordered_list_marker(state, next_line);
            if pos_after_marker < 0 {
                break;
            }
            start = state.b_marks[next_line] + state.t_shift[next_line];
        } else {
            pos_after_marker = skip_bullet_list_marker(state, next_line);
            if pos_after_marker < 0 {
                break;
            }
        }
        if marker_char != state.byte(pos_after_marker as usize - 1) {
            break;
        }
    }
    let t = if is_ordered { state.push("ordered_list_close", "ol", -1) } else { state.push("bullet_list_close", "ul", -1) };
    t.markup = (marker_char as char).to_string();
    if let Some(m) = state.tokens[list_tok_idx].map.as_mut() {
        m[1] = next_line;
    }
    state.line = next_line;
    state.parent_type = old_parent_type;
    if tight {
        mark_tight_paragraphs(state, list_tok_idx);
    }
    true
}

// ---------------------------------------------------------------- reference

const MAX_LABEL_LENGTH: usize = 999;

fn line_end(state: &StateBlock, line: usize) -> usize {
    (state.e_marks[line] + 1).min(state.src.len())
}

fn get_next_line_pos(state: &mut StateBlock, next_line: usize) -> isize {
    let end_line = state.line_max;
    if next_line >= end_line || state.is_empty(next_line) {
        return -1;
    }
    let mut is_continuation = false;
    if state.s_count[next_line] - state.blk_indent > 3 {
        is_continuation = true;
    }
    if state.s_count[next_line] < 0 {
        is_continuation = true;
    }
    if !is_continuation {
        let old = state.parent_type;
        state.parent_type = "reference";
        let terminate = state.terminates("reference", next_line, end_line);
        state.parent_type = old;
        if terminate {
            return -1;
        }
    }
    (state.b_marks[next_line] + state.t_shift[next_line]) as isize
}

pub fn reference(state: &mut StateBlock, start_line: usize, _end_line: usize, silent: bool) -> bool {
    let src = state.src;
    let sb = src.as_bytes();
    let byte = |p: usize| *sb.get(p).unwrap_or(&0);
    let mut pos = state.b_marks[start_line] + state.t_shift[start_line];
    let mut next_line = start_line + 1;
    if state.s_count[start_line] - state.blk_indent >= 4 {
        return false;
    }
    if byte(pos) != b'[' {
        return false;
    }
    let mut max = line_end(state, start_line);
    let mut raw_label = String::new();
    let mut label_end: isize = -1;
    pos += 1;
    let mut segment_start = pos;
    while pos < max {
        if raw_label.len() + pos - segment_start > MAX_LABEL_LENGTH * 2 * 3 {
            return false;
        }
        let mut ch = byte(pos);
        if ch == b'[' {
            return false;
        }
        if ch == b']' {
            label_end = pos as isize;
            break;
        }
        if ch == b'\\' {
            pos += 1;
            ch = byte(pos);
        }
        if ch == b'\n' && pos < max {
            let np = get_next_line_pos(state, next_line);
            if np < 0 {
                return false;
            }
            raw_label.push_str(&src[segment_start..max]);
            pos = np as usize;
            segment_start = pos;
            max = line_end(state, next_line);
            next_line += 1;
            continue;
        }
        pos += 1;
    }
    if label_end < 0 || byte(label_end as usize + 1) != b':' {
        return false;
    }
    let label_end = label_end as usize;
    raw_label.push_str(&src[segment_start..label_end]);
    if js_len(&raw_label) > MAX_LABEL_LENGTH && raw_label.chars().count() > MAX_LABEL_LENGTH {
        return false;
    }
    pos = label_end + 2;
    while pos < max {
        let ch = byte(pos);
        if ch == b'\n' {
            let np = get_next_line_pos(state, next_line);
            if np < 0 {
                break;
            }
            pos = np as usize;
            max = line_end(state, next_line);
            next_line += 1;
        } else if ch == b' ' || ch == b'\t' {
            pos += 1;
        } else {
            break;
        }
    }
    let dest = super::inline::parse_link_destination(src, pos, max);
    if !dest.ok {
        return false;
    }
    let href = state.md.normalize_link(&dest.s);
    if !state.md.validate_link(&href) {
        return false;
    }
    pos = dest.pos;
    let dest_end_pos = pos;
    let dest_end_max = max;
    let dest_end_line_no = next_line;
    while pos < max {
        let ch = byte(pos);
        if ch == b'\n' {
            let np = get_next_line_pos(state, next_line);
            if np < 0 {
                break;
            }
            pos = np as usize;
            max = line_end(state, next_line);
            next_line += 1;
        } else if ch == b' ' || ch == b'\t' {
            pos += 1;
        } else {
            break;
        }
    }
    let title_start = pos;
    let mut title_res = super::inline::parse_link_title(src, pos, max, None);
    while title_res.can_continue {
        let np = get_next_line_pos(state, next_line);
        if np < 0 {
            break;
        }
        pos = np as usize;
        max = line_end(state, next_line);
        next_line += 1;
        title_res = super::inline::parse_link_title(src, pos, max, Some(&title_res));
    }
    let mut title;
    if title_start != dest_end_pos && title_res.ok {
        title = title_res.s.clone();
        pos = title_res.pos;
    } else {
        title = String::new();
        pos = dest_end_pos;
        max = dest_end_max;
        next_line = dest_end_line_no;
    }
    while pos < max {
        let c = byte(pos);
        if !(c == b' ' || c == b'\t') {
            break;
        }
        pos += 1;
    }
    if pos < max && byte(pos) != b'\n' && !title.is_empty() {
        title = String::new();
        pos = dest_end_pos;
        max = dest_end_max;
        next_line = dest_end_line_no;
        while pos < max {
            let c = byte(pos);
            if !(c == b' ' || c == b'\t') {
                break;
            }
            pos += 1;
        }
    }
    if pos < max && byte(pos) != b'\n' {
        return false;
    }
    let label = normalize_reference(&raw_label);
    if label.is_empty() {
        return false;
    }
    if silent {
        return true;
    }
    state.env.references.entry(label).or_insert((href, title));
    let t = state.push("reference_definition", "", 0);
    t.map = Some([start_line, next_line]);
    t.hidden = true;
    state.line = next_line;
    true
}

// ---------------------------------------------------------------- html_block

pub const JS_S: &str = r"[\t\n\x0B\x0C\r \u{A0}\u{1680}\u{2000}-\u{200A}\u{2028}\u{2029}\u{202F}\u{205F}\u{3000}\u{FEFF}]";

pub static HTML_OPEN_CLOSE_TAG_SRC: LazyLock<String> = LazyLock::new(|| {
    let s = JS_S;
    let open_tag = format!(r#"<[A-Za-z][A-Za-z0-9\-]*(?:{s}+[a-zA-Z_:][a-zA-Z0-9:._-]*(?:{s}*={s}*(?:[^"'=<>`\x00-\x20]+|'[^']*'|"[^"]*"))?)*{s}*/?>"#);
    let close_tag = format!(r"</[A-Za-z][A-Za-z0-9\-]*{s}*>");
    format!("(?:{open_tag}|{close_tag})")
});

pub static HTML_OPEN_CLOSE_TAG_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(&format!("^{}", *HTML_OPEN_CLOSE_TAG_SRC)).unwrap());

static HTML_SEQ7_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(&format!("^{}{}*$", *HTML_OPEN_CLOSE_TAG_SRC, JS_S)).unwrap());

const HTML_BLOCKS: &[&str] = &[
    "address",
    "article",
    "aside",
    "base",
    "basefont",
    "blockquote",
    "body",
    "caption",
    "center",
    "col",
    "colgroup",
    "dd",
    "details",
    "dialog",
    "dir",
    "div",
    "dl",
    "dt",
    "fieldset",
    "figcaption",
    "figure",
    "footer",
    "form",
    "frame",
    "frameset",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "head",
    "header",
    "hr",
    "html",
    "iframe",
    "legend",
    "li",
    "link",
    "main",
    "menu",
    "menuitem",
    "nav",
    "noframes",
    "ol",
    "optgroup",
    "option",
    "p",
    "param",
    "search",
    "section",
    "summary",
    "table",
    "tbody",
    "td",
    "tfoot",
    "th",
    "thead",
    "title",
    "tr",
    "track",
    "ul",
];

fn starts_with_ci(s: &str, prefix: &str) -> bool {
    s.len() >= prefix.len() && s.as_bytes()[..prefix.len()].eq_ignore_ascii_case(prefix.as_bytes())
}

fn contains_ci(hay: &str, needle: &str) -> bool {
    let h = hay.as_bytes();
    let n = needle.as_bytes();
    if n.len() > h.len() {
        return false;
    }
    (0..=h.len() - n.len()).any(|i| h[i..i + n.len()].eq_ignore_ascii_case(n))
}

/// Which of markdown-it's `HTML_SEQUENCES` opens on this line.
fn html_sequence_start(line: &str) -> Option<usize> {
    let b = line.as_bytes();
    // 1: ^<(script|pre|style|textarea)(?=(\s|>|$))  /i
    for t in ["script", "pre", "style", "textarea"] {
        if b.len() > t.len() && starts_with_ci(&line[1..], t) {
            let rest = &line[1 + t.len()..];
            match rest.chars().next() {
                None => return Some(0),
                Some(c) if c == '>' || is_js_space(c) => return Some(0),
                _ => {}
            }
        } else if b.len() == 1 + t.len() && starts_with_ci(&line[1..], t) {
            return Some(0);
        }
    }
    if line.starts_with("<!--") {
        return Some(1);
    }
    if line.starts_with("<?") {
        return Some(2);
    }
    if b.len() > 2 && b[1] == b'!' && b[2].is_ascii_alphabetic() {
        return Some(3);
    }
    if line.starts_with("<![CDATA[") {
        return Some(4);
    }
    // 6: ^</?(blocks)(?=(\s|/?>|$))  /i
    let name_start = if b.len() > 1 && b[1] == b'/' { 2 } else { 1 };
    let mut ne = name_start;
    while ne < b.len() && b[ne].is_ascii_alphanumeric() {
        ne += 1;
    }
    if ne > name_start {
        let name = line[name_start..ne].to_ascii_lowercase();
        // The alternation tries each name in order; a longer name only matches
        // when the shorter alternatives fail the lookahead.
        for blk in HTML_BLOCKS {
            if name.starts_with(blk) {
                let after = &line[name_start + blk.len()..];
                let ok = match after.chars().next() {
                    None => true,
                    Some('>') => true,
                    Some('/') => after[1..].starts_with('>'),
                    Some(c) => is_js_space(c),
                };
                if ok {
                    return Some(5);
                }
            }
        }
    }
    if HTML_SEQ7_RE.is_match(line) {
        return Some(6);
    }
    None
}

fn html_sequence_end(i: usize, line: &str) -> bool {
    match i {
        0 => ["</script>", "</pre>", "</style>", "</textarea>"].iter().any(|t| contains_ci(line, t)),
        1 => line.contains("-->"),
        2 => line.contains("?>"),
        3 => line.contains('>'),
        4 => line.contains("]]>"),
        _ => line.is_empty(),
    }
}

pub fn html_block(state: &mut StateBlock, start_line: usize, end_line: usize, silent: bool) -> bool {
    let mut pos = state.b_marks[start_line] + state.t_shift[start_line];
    let mut max = state.e_marks[start_line];
    if state.s_count[start_line] - state.blk_indent >= 4 {
        return false;
    }
    if !state.md.options.html {
        return false;
    }
    if state.byte(pos) != b'<' {
        return false;
    }
    let line_text = &state.src[pos..max];
    let Some(i) = html_sequence_start(line_text) else { return false };
    if silent {
        return i != 6;
    }
    let mut next_line = start_line + 1;
    let ends_on_blank_line = i >= 5;
    if !html_sequence_end(i, line_text) {
        while next_line < end_line {
            if state.s_count[next_line] < state.blk_indent && (ends_on_blank_line || !state.is_empty(next_line)) {
                break;
            }
            pos = state.b_marks[next_line] + state.t_shift[next_line];
            max = state.e_marks[next_line];
            let lt = &state.src[pos..max];
            if html_sequence_end(i, lt) {
                if !lt.is_empty() {
                    next_line += 1;
                }
                break;
            }
            next_line += 1;
        }
    }
    state.line = next_line;
    let content = state.get_lines(start_line, next_line, state.blk_indent, true);
    let t = state.push("html_block", "", 0);
    t.map = Some([start_line, next_line]);
    t.content = content;
    true
}

// ---------------------------------------------------------------- heading

pub fn heading(state: &mut StateBlock, start_line: usize, _end_line: usize, silent: bool) -> bool {
    let mut pos = state.b_marks[start_line] + state.t_shift[start_line];
    let mut max = state.e_marks[start_line];
    if state.s_count[start_line] - state.blk_indent >= 4 {
        return false;
    }
    let mut ch = state.byte(pos);
    if ch != b'#' || pos >= max {
        return false;
    }
    let mut level = 1;
    pos += 1;
    ch = state.byte(pos);
    while ch == b'#' && pos < max && level <= 6 {
        level += 1;
        pos += 1;
        ch = state.byte(pos);
    }
    if level > 6 || (pos < max && !(ch == b' ' || ch == b'\t')) {
        return false;
    }
    if silent {
        return true;
    }
    max = state.skip_spaces_back(max, pos);
    let tmp = state.skip_chars_back(max, b'#', pos);
    if tmp > pos && (state.byte(tmp - 1) == b' ' || state.byte(tmp - 1) == b'\t') {
        max = tmp;
    }
    state.line = start_line + 1;
    let tag: &'static str = ["h1", "h2", "h3", "h4", "h5", "h6"][level - 1];
    let line = state.line;
    let content = ascii_trim(&state.src[pos..max.max(pos)]).to_string();
    let t = state.push("heading_open", tag, 1);
    t.markup = "#".repeat(level);
    t.map = Some([start_line, line]);
    let t = state.push("inline", "", 0);
    t.content = content;
    t.map = Some([start_line, line]);
    t.children = Some(Vec::new());
    let t = state.push("heading_close", tag, -1);
    t.markup = "#".repeat(level);
    true
}

pub fn lheading(state: &mut StateBlock, start_line: usize, end_line: usize, _silent: bool) -> bool {
    if state.s_count[start_line] - state.blk_indent >= 4 {
        return false;
    }
    let old_parent_type = state.parent_type;
    state.parent_type = "paragraph";
    let mut level = 0;
    let mut marker = 0u8;
    let mut next_line = start_line + 1;
    while next_line < end_line && !state.is_empty(next_line) {
        if state.s_count[next_line] - state.blk_indent > 3 {
            next_line += 1;
            continue;
        }
        if state.s_count[next_line] >= state.blk_indent {
            let mut pos = state.b_marks[next_line] + state.t_shift[next_line];
            let max = state.e_marks[next_line];
            if pos < max {
                marker = state.byte(pos);
                if marker == b'-' || marker == b'=' {
                    pos = state.skip_chars(pos, marker);
                    pos = state.skip_spaces(pos);
                    if pos >= max {
                        level = if marker == b'=' { 1 } else { 2 };
                        break;
                    }
                }
            }
        }
        if state.s_count[next_line] < 0 {
            next_line += 1;
            continue;
        }
        if state.terminates("paragraph", next_line, end_line) {
            break;
        }
        next_line += 1;
    }
    if level == 0 {
        state.parent_type = old_parent_type;
        return false;
    }
    let content = ascii_trim(&state.get_lines(start_line, next_line, state.blk_indent, false)).to_string();
    state.line = next_line + 1;
    let tag: &'static str = if level == 1 { "h1" } else { "h2" };
    let line = state.line;
    let t = state.push("heading_open", tag, 1);
    t.markup = (marker as char).to_string();
    t.map = Some([start_line, line]);
    let t = state.push("inline", "", 0);
    t.content = content;
    t.map = Some([start_line, line - 1]);
    t.children = Some(Vec::new());
    let t = state.push("heading_close", tag, -1);
    t.markup = (marker as char).to_string();
    state.parent_type = old_parent_type;
    true
}

pub fn paragraph(state: &mut StateBlock, start_line: usize, end_line: usize, _silent: bool) -> bool {
    let old_parent_type = state.parent_type;
    let mut next_line = start_line + 1;
    state.parent_type = "paragraph";
    while next_line < end_line && !state.is_empty(next_line) {
        if state.s_count[next_line] - state.blk_indent > 3 {
            next_line += 1;
            continue;
        }
        if state.s_count[next_line] < 0 {
            next_line += 1;
            continue;
        }
        if state.terminates("paragraph", next_line, end_line) {
            break;
        }
        next_line += 1;
    }
    let content = ascii_trim(&state.get_lines(start_line, next_line, state.blk_indent, false)).to_string();
    state.line = next_line;
    let line = state.line;
    state.push("paragraph_open", "p", 1).map = Some([start_line, line]);
    let t = state.push("inline", "", 0);
    t.content = content;
    t.map = Some([start_line, line]);
    t.children = Some(Vec::new());
    state.push("paragraph_close", "p", -1);
    state.parent_type = old_parent_type;
    true
}
