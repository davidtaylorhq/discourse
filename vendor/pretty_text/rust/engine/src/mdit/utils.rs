use crate::gen::entities::ENTITIES;
use crate::gen::unicode_tables::{UC_P, UC_S};

fn in_table(table: &[(u32, u32)], c: u32) -> bool {
    table
        .binary_search_by(|&(lo, hi)| {
            if hi < c {
                std::cmp::Ordering::Less
            } else if lo > c {
                std::cmp::Ordering::Greater
            } else {
                std::cmp::Ordering::Equal
            }
        })
        .is_ok()
}

/// uc.micro `P` (Unicode punctuation).
pub fn is_uc_p(c: char) -> bool {
    let c = c as u32;
    if c < 128 {
        return matches!(c as u8, b'!'..=b'#' | b'%'..=b'*' | b','..=b'/' | b':' | b';' | b'?' | b'@' | b'['..=b']' | b'_' | b'{' | b'}');
    }
    in_table(UC_P, c)
}

/// markdown-it `isPunctChar`: Unicode punctuation or symbol.
pub fn is_punct_char(c: char) -> bool {
    if (c as u32) < 128 {
        return (c as u8).is_ascii_punctuation();
    }
    in_table(UC_P, c as u32) || in_table(UC_S, c as u32)
}

/// `isPunctChar(String.fromCharCode(charCodeAt(i)))` as JS sees it: astral
/// characters arrive as a lone surrogate and never match.
pub fn is_punct_unit(c: char) -> bool {
    (c as u32) <= 0xFFFF && is_punct_char(c)
}

pub fn is_space(c: u32) -> bool {
    c == 9 || c == 32
}

pub fn is_white_space(c: u32) -> bool {
    if (0x2000..=0x200A).contains(&c) {
        return true;
    }
    matches!(c, 0x09 | 0x0A | 0x0B | 0x0C | 0x0D | 0x20 | 0xA0 | 0x1680 | 0x202F | 0x205F | 0x3000)
}

pub fn is_md_ascii_punct(c: u32) -> bool {
    matches!(c, 33..=47 | 58..=64 | 91..=96 | 123..=126)
}

/// JS `\s` / `String.prototype.trim` whitespace.
pub fn is_js_space(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n' | '\u{0B}' | '\u{0C}' | '\r' | ' ' | '\u{A0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200A}' | '\u{2028}' | '\u{2029}' | '\u{202F}' | '\u{205F}' | '\u{3000}' | '\u{FEFF}'
    )
}

pub fn js_trim(s: &str) -> &str {
    s.trim_matches(is_js_space)
}

pub fn js_trim_end(s: &str) -> &str {
    s.trim_end_matches(is_js_space)
}

pub fn is_js_word(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

pub fn escape_html(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 8);
    escape_html_into(&mut out, s);
    out
}

pub fn escape_html_into(out: &mut String, s: &str) {
    let bytes = s.as_bytes();
    let mut last = 0;
    for (i, &b) in bytes.iter().enumerate() {
        let rep = match b {
            b'&' => "&amp;",
            b'<' => "&lt;",
            b'>' => "&gt;",
            b'"' => "&quot;",
            _ => continue,
        };
        out.push_str(&s[last..i]);
        out.push_str(rep);
        last = i + 1;
    }
    out.push_str(&s[last..]);
}

pub fn is_valid_entity_code(c: u32) -> bool {
    if (0xD800..=0xDFFF).contains(&c) {
        return false;
    }
    if (0xFDD0..=0xFDEF).contains(&c) {
        return false;
    }
    if (c & 0xFFFF) == 0xFFFF || (c & 0xFFFF) == 0xFFFE {
        return false;
    }
    if c <= 8 || c == 11 || (14..=31).contains(&c) || (127..=159).contains(&c) {
        return false;
    }
    c <= 0x10FFFF
}

pub fn from_code_point(c: u32) -> char {
    char::from_u32(c).unwrap_or('\u{FFFD}')
}

pub fn lookup_entity(name: &str) -> Option<&'static str> {
    ENTITIES.binary_search_by(|&(n, _)| n.cmp(name)).ok().map(|i| ENTITIES[i].1)
}

fn is_escapable(c: u8) -> bool {
    matches!(c, b'!'..=b'/' | b':'..=b'@' | b'['..=b'`' | b'{'..=b'~')
}

pub fn unescape_md(s: &str) -> String {
    if !s.contains('\\') {
        return s.to_string();
    }
    let b = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    let mut last = 0;
    while i < b.len() {
        if b[i] == b'\\' && i + 1 < b.len() && is_escapable(b[i + 1]) {
            out.push_str(&s[last..i]);
            last = i + 1;
            i += 2;
            continue;
        }
        i += 1;
    }
    out.push_str(&s[last..]);
    out
}

/// Decodes backslash escapes and entity references (`UNESCAPE_ALL_RE`).
pub fn unescape_all(s: &str) -> String {
    if !s.contains('\\') && !s.contains('&') {
        return s.to_string();
    }
    let b = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    let mut last = 0;
    while i < b.len() {
        if b[i] == b'\\' && i + 1 < b.len() && is_escapable(b[i + 1]) {
            out.push_str(&s[last..i]);
            last = i + 1;
            i += 2;
            continue;
        }
        if b[i] == b'&' {
            // &([a-z#][a-z0-9]{1,31});  case-insensitive
            let start = i + 1;
            if start < b.len() && (b[start].is_ascii_alphabetic() || b[start] == b'#') {
                let mut j = start + 1;
                while j < b.len() && j - start <= 32 && b[j].is_ascii_alphanumeric() {
                    j += 1;
                }
                let n = j - start - 1;
                if (1..=31).contains(&n) && j < b.len() && b[j] == b';' {
                    let name = &s[start..j];
                    if let Some(rep) = decode_entity_name(name) {
                        out.push_str(&s[last..i]);
                        out.push_str(&rep);
                        last = j + 1;
                        i = j + 1;
                        continue;
                    }
                    i = j + 1;
                    continue;
                }
            }
        }
        i += 1;
    }
    out.push_str(&s[last..]);
    out
}

fn decode_entity_name(name: &str) -> Option<String> {
    let nb = name.as_bytes();
    if nb[0] == b'#' {
        // ^#((?:x[a-f0-9]{1,8}|[0-9]{1,8}))$
        let rest = &name[1..];
        let code = if rest.starts_with('x') || rest.starts_with('X') {
            let h = &rest[1..];
            if h.is_empty() || h.len() > 8 || !h.bytes().all(|c| c.is_ascii_hexdigit()) {
                return None;
            }
            u32::from_str_radix(h, 16).ok()?
        } else {
            if rest.is_empty() || rest.len() > 8 || !rest.bytes().all(|c| c.is_ascii_digit()) {
                return None;
            }
            rest.parse::<u32>().ok()?
        };
        if is_valid_entity_code(code) {
            return Some(from_code_point(code).to_string());
        }
        return None;
    }
    lookup_entity(name).map(|s| s.to_string())
}

/// `normalizeReference`
pub fn normalize_reference(s: &str) -> String {
    let t = js_trim(s);
    let mut out = String::with_capacity(t.len());
    let mut in_ws = false;
    for c in t.chars() {
        if is_js_space(c) {
            if !in_ws {
                out.push(' ');
            }
            in_ws = true;
        } else {
            in_ws = false;
            out.push(c);
        }
    }
    out.to_lowercase().to_uppercase()
}

pub fn ascii_trim(s: &str) -> &str {
    s.trim_matches(|c| c == ' ' || c == '\t' || c == '\n' || c == '\r')
}

/// The character starting at byte `pos`, as a code point (0 past the end).
#[inline]
pub fn char_at(s: &str, pos: usize) -> u32 {
    match s.get(pos..) {
        Some(rest) => rest.chars().next().map(|c| c as u32).unwrap_or(0),
        None => 0,
    }
}

/// The character ending at byte `pos`.
#[inline]
pub fn char_before(s: &str, pos: usize) -> Option<char> {
    s[..pos].chars().next_back()
}

/// JS `charCodeAt` on the character before `pos`: astral characters give the
/// low surrogate.
#[inline]
pub fn unit_before(s: &str, pos: usize) -> u32 {
    match char_before(s, pos) {
        Some(c) if (c as u32) > 0xFFFF => 0xDC00 + ((c as u32 - 0x10000) & 0x3FF),
        Some(c) => c as u32,
        None => 0,
    }
}

/// JS `charCodeAt` on the character at `pos`: astral characters give the high
/// surrogate.
#[inline]
pub fn unit_at(s: &str, pos: usize) -> u32 {
    let c = char_at(s, pos);
    if c > 0xFFFF {
        0xD800 + ((c - 0x10000) >> 10)
    } else {
        c
    }
}

/// Length of a string in UTF-16 code units.
pub fn js_len(s: &str) -> usize {
    utf16_starts(s.as_bytes())
}

/// `isPunctChar(String.fromCharCode(code))`; a lone surrogate is never punctuation.
pub fn is_punct_code(c: u32) -> bool {
    match char::from_u32(c) {
        Some(ch) => is_punct_char(ch),
        None => false,
    }
}

/// Counts by bytes, which the compiler vectorizes: every character starts one unit, and a four-byte one has two.
fn utf16_starts(b: &[u8]) -> usize {
    b.chunks(255).map(|c| c.iter().map(|&b| u8::from(b as i8 >= -0x40) + u8::from(b >= 0xF0)).fold(0u8, u8::wrapping_add) as usize).sum()
}

/// The first character with at least `units` UTF-16 units before it.
pub fn utf16_to_byte(s: &str, units: usize) -> Option<usize> {
    let (mut n, mut at) = (0, 0);
    for chunk in s.as_bytes().chunks(255) {
        let more = utf16_starts(chunk);
        if n + more >= units {
            break;
        }
        n += more;
        at += chunk.len();
    }
    while !s.is_char_boundary(at) {
        at += 1;
    }
    for (i, c) in s[at..].char_indices() {
        if n >= units {
            return Some(at + i);
        }
        n += c.len_utf16();
    }
    (n >= units).then_some(s.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf16_offsets() {
        let s = "aé中😀".repeat(400);
        for units in 0..=2002 {
            let expected = s.char_indices().map(|(i, _)| i).chain([s.len()]).find(|&i| s[..i].encode_utf16().count() >= units);
            assert_eq!(utf16_to_byte(&s, units), expected);
            assert_eq!(expected.map(|i| js_len(&s[..i])), expected.map(|i| s[..i].encode_utf16().count()));
        }
    }
}
