//! plugins/discourse-math/assets/javascripts/lib/discourse-markdown/discourse-math.js

use crate::prelude::*;
use pretty_text_engine::mdit::utils::{escape_html, is_md_ascii_punct, is_white_space, js_trim};

const DOLLAR: u32 = 36;
const PERCENT: u32 = 37;
const MAX_INLINE_MATH_LENGTH: usize = 2000;
const ADDITIONAL_PUNCTUATION: &[u32] = &[0x3001, 0x3002, 0xff0c, 0xff1a, 0xff1b, 0xff0e, 0xff1f, 0xff01, 0x060c, 0x061b, 0x061f, 0x0e2f];

pub struct Math {
    math: bool,
    asciimath: bool,
    latex: bool,
}

/// `features.x ??= true` after registerOptions: a missing setting leaves the feature on.
fn feature(s: &SettingValue) -> bool {
    matches!(s, SettingValue::None) || s.truthy()
}

// Inline rules, in registration order.
const ASCIIMATH: u32 = 0;
const PAREN: u32 = 1;
const DOLLAR_RULE: u32 = 2;

impl Extension for Math {
    const REQUIREMENTS: Requirements = Requirements {
        settings: &["discourse_math_enabled", "discourse_math_enable_asciimath", "discourse_math_provider", "discourse_math_enable_latex_delimiters"],
        translations: &[],
    };

    fn new(s: Settings, _: Vec<String>) -> Math {
        let ascii = setting(&s, "discourse_math_enable_asciimath");
        Math {
            math: feature(setting(&s, "discourse_math_enabled")),
            asciimath: match ascii {
                SettingValue::None => true,
                v => v.truthy() && setting(&s, "discourse_math_provider").text() == Some("mathjax"),
            },
            latex: feature(setting(&s, "discourse_math_enable_latex_delimiters")),
        }
    }
}

impl Plugin for Math {
    fn register(&self) -> Registration {
        let mut r = Registration::new("discourse-math", true).allow(&["span.math", "span.asciimath", "div.math"]);
        if !self.math {
            return r;
        }
        r.render_rules.push(RenderRule { kind: "math_inline".into(), with_meta_only: false });
        r.render_rules.push(RenderRule { kind: "math_block".into(), with_meta_only: false });
        // Rule ids are positions in this list, so disabled rules keep a slot that never fires.
        let off = |name: &str| InlineRule { name: name.into(), placement: Placement::Push, triggers: String::new() };
        r.inline_rules.push(if self.asciimath {
            InlineRule { name: "asciimath".into(), placement: Placement::After("escape".into()), triggers: "%".into() }
        } else {
            off("asciimath")
        });
        r.inline_rules.push(if self.latex {
            InlineRule { name: "math-paren".into(), placement: Placement::Before("text".into()), triggers: "\\".into() }
        } else {
            off("math-paren")
        });
        r.inline_rules.push(InlineRule { name: "math".into(), placement: Placement::After("escape".into()), triggers: "$".into() });
        r.block_rules.push(BlockRule {
            name: "math".into(),
            placement: Placement::After("code".into()),
            alt: vec!["paragraph".into(), "reference".into(), "blockquote".into(), "list".into()],
            triggers: if self.latex { "$\\".into() } else { "$".into() },
        });
        r
    }

    fn inline(&self, rule: u32, src: &str, pos: usize, max: usize, partial: bool, silent: bool) -> Result<Option<InlineMatch>, ()> {
        match rule {
            ASCIIMATH => math_input(src, pos, max, partial, silent, PERCENT),
            PAREN => math_input_delimited(src, pos, max, partial, silent, "\\(", "\\)"),
            DOLLAR_RULE => math_input(src, pos, max, partial, silent, DOLLAR),
            _ => Ok(None),
        }
    }

    fn block(&self, _: u32, start_line: u32, lines: &[Line], blk_indent: i32, partial: bool, silent: bool) -> Result<Option<BlockMatch>, ()> {
        block_math(start_line, lines, blk_indent, partial, silent, self.latex)
    }

    fn render(&self, _: u32, token: Token, _: String) -> String {
        let escaped = escape_html(&token.content);
        if token.kind == "math_block" {
            return format!("<div class='math'>\n{escaped}\n</div>\n");
        }
        let class = if token.meta.as_deref() == Some("asciimath") { "asciimath" } else { "math" };
        format!("<span class='{class}'>{escaped}</span>")
    }
}

fn is_safe_boundary(code: u32, delimiter: u32) -> bool {
    // `md.utils.isPunctChar` gets a number here, which never matches.
    code != delimiter && (is_white_space(code) || is_md_ascii_punct(code) || ADDITIONAL_PUNCTUATION.contains(&code))
}

fn is_escaped(src: &str, index: usize) -> bool {
    src[..index].bytes().rev().take_while(|&b| b == b'\\').count() % 2 == 1
}

fn inline_token(content: &str, math_type: &str) -> Token {
    Token { content: content.into(), meta: Some(math_type.into()), ..Token::new("math_inline", "", 0) }
}

fn math_input(src: &str, pos: usize, max: usize, partial: bool, silent: bool, delim: u32) -> Result<Option<InlineMatch>, ()> {
    let b = src.as_bytes();
    if silent || b.get(pos).map(|&c| c as u32) != Some(delim) || max < pos + 2 {
        return Ok(None);
    }
    if b.get(pos + 1).map(|&c| c as u32) == Some(delim) {
        return Ok(None);
    }
    if char_before(src, pos).is_some_and(|prev| !is_safe_boundary(prev, delim)) {
        return Ok(None);
    }
    // Math with a newline in it is refused, so the search for the end stops at one.
    let end = (pos + 1..max).find(|&i| b[i] == b'\n' || (b[i] as u32 == delim && !is_escaped(src, i)));
    let found = match end {
        Some(i) if b[i] == b'\n' => return Ok(None),
        Some(i) if i + 1 < max || !partial => i,
        _ if partial => return Err(()),
        _ => return Ok(None),
    };
    if found < max
        && let Some(next) = char_at(src, found + 1).filter(|&c| c != 0)
        && !is_safe_boundary(next, delim)
    {
        return Ok(None);
    }
    let data = &src[pos + 1..found];
    let ty = if delim == DOLLAR { "tex" } else { "asciimath" };
    Ok(Some(InlineMatch { end: found + 1, tokens: vec![inline_token(data, ty)] }))
}

fn find_closing_delimiter(src: &str, start: usize, max: usize, partial: bool, close: &str) -> Result<Option<usize>, ()> {
    // The limit counts UTF-16 units, as JavaScript does.
    let mut unit = 0;
    for (off, c) in src[start..max].char_indices() {
        let i = start + off;
        if c == '\n' || unit + close.len() > MAX_INLINE_MATH_LENGTH {
            return Ok(None);
        }
        if src[i..max].starts_with(close) && !is_escaped(src, i) {
            return Ok(Some(i));
        }
        unit += c.len_utf16();
    }
    if partial { Err(()) } else { Ok(None) }
}

fn math_input_delimited(src: &str, pos: usize, max: usize, partial: bool, silent: bool, open: &str, close: &str) -> Result<Option<InlineMatch>, ()> {
    if silent || max < pos + open.len() || !src[pos..].starts_with(open) {
        return Ok(None);
    }
    let start = pos + open.len();
    let Some(end) = find_closing_delimiter(src, start, max, partial, close)?.filter(|&end| end > start) else { return Ok(None) };
    Ok(Some(InlineMatch { end: end + close.len(), tokens: vec![inline_token(&src[start..end], "tex")] }))
}

fn only_space(s: &str) -> bool {
    s.bytes().all(|b| b == b' ' || b == b'\t')
}

fn dollar_marker(line: &str) -> bool {
    line.starts_with("$$") && only_space(&line[2..])
}

fn bracket_start(line: &str) -> bool {
    line.starts_with("\\[") && only_space(&line[2..])
}

fn bracket_end(line: &str) -> bool {
    line.starts_with("\\]") && only_space(&line[2..])
}

fn block_token(content: String) -> Token {
    Token { content, ..Token::block("math_block", "", 0) }
}

fn block_math(start_line: u32, lines: &[Line], blk_indent: i32, partial: bool, silent: bool, latex: bool) -> Result<Option<BlockMatch>, ()> {
    let Some(raw) = lines.first().map(Line::text) else { return Ok(None) };
    let line = js_trim(raw);
    let mut patterns = vec![("$$", "$$")];
    if latex {
        patterns.push(("\\[", "\\]"));
    }
    for (s, e) in patterns {
        if line.starts_with(s) && line.ends_with(e) && line.encode_utf16().count() > s.len() + e.len() {
            if silent {
                return Ok(Some(BlockMatch { next_line: start_line + 1, tokens: Vec::new() }));
            }
            let content = js_trim(&line[s.len()..line.len() - e.len()]);
            if content.is_empty() {
                return Ok(None);
            }
            return Ok(Some(BlockMatch { next_line: start_line + 1, tokens: vec![block_token(content.to_string())] }));
        }
    }
    let end_marker: fn(&str) -> bool = if dollar_marker(raw) {
        dollar_marker
    } else if latex && bracket_start(raw) {
        bracket_end
    } else {
        return Ok(None);
    };
    if silent {
        return Ok(Some(BlockMatch { next_line: start_line + 1, tokens: Vec::new() }));
    }
    let mut next = 0;
    let closed = loop {
        next += 1;
        if next >= lines.len() {
            break false;
        }
        if end_marker(lines[next].text()) {
            break true;
        }
    };
    if partial && !closed {
        return Err(());
    }
    let content = get_lines(lines, 1, next, blk_indent, false);
    let next_line = start_line + next as u32 + u32::from(closed);
    Ok(Some(BlockMatch { next_line, tokens: vec![block_token(content)] }))
}

/// `src.charCodeAt(i)` for a UTF-8 byte offset: the UTF-16 unit JavaScript sees there,
/// or the low surrogate when `i` points just past an astral character's start.
fn char_at(src: &str, i: usize) -> Option<u32> {
    src.get(i..)?.chars().next().map(|c| if (c as u32) > 0xFFFF { 0xD800 } else { c as u32 })
}

/// `src.charCodeAt(i - 1)` for a UTF-8 byte offset.
fn char_before(src: &str, i: usize) -> Option<u32> {
    src.get(..i)?.chars().next_back().map(|c| if (c as u32) > 0xFFFF { 0xDC00 } else { c as u32 })
}
