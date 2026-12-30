//! Compiles regular expressions written for JavaScript's `u` flag with `fancy-regex`.
//!
//! Watched words and censored words arrive as JavaScript sources. The translation keeps
//! JavaScript's meaning for the escapes and the dot where the two syntaxes differ, and
//! refuses what it can't translate, so the caller can fall back to the JavaScript engine.

use crate::cache::Cache;
use fancy_regex::{Regex, RegexBuilder};

const JS_SPACE: &str = r"\t\n\x0B\x0C\r \xA0\x{1680}\x{2000}-\x{200A}\x{2028}\x{2029}\x{202F}\x{205F}\x{3000}\x{FEFF}";
const JS_WORD: &str = "0-9A-Za-z_";
const JS_DIGIT: &str = "0-9";
const LINE_TERMINATORS: &str = r"\n\r\x{2028}\x{2029}";

static CACHE: Cache<(String, bool), Result<Regex, String>> = Cache::new(1024);

/// Compiles `source` as `new RegExp(source, ignore_case ? "gui" : "gu")` would; results are cached.
pub fn compile(source: &str, ignore_case: bool) -> Result<Regex, String> {
    let key = (source.to_string(), ignore_case);
    if let Some(found) = CACHE.get(&key) {
        return found;
    }
    let compiled = translate(source).and_then(|pattern| {
        RegexBuilder::new(&if ignore_case { format!("(?i){pattern}") } else { pattern })
            .backtrack_limit(1_000_000)
            .build()
            .map_err(|e| format!("{source}: {e}"))
    });
    CACHE.insert(key, compiled.clone());
    compiled
}

fn translate(source: &str) -> Result<String, String> {
    let unsupported = |what: &str| Err(format!("{source}: {what}"));
    let chars: Vec<char> = source.chars().collect();
    let mut out = String::with_capacity(source.len() + 16);
    let mut in_class = false;
    let mut class_start = false;
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let at_class_start = class_start;
        class_start = false;
        match c {
            '\\' => {
                let Some(&e) = chars.get(i + 1) else { return unsupported("trailing backslash") };
                i += 2;
                match e {
                    'd' => push_class(&mut out, JS_DIGIT, false, in_class),
                    'D' => push_class(&mut out, JS_DIGIT, true, in_class),
                    'w' => push_class(&mut out, JS_WORD, false, in_class),
                    'W' => push_class(&mut out, JS_WORD, true, in_class),
                    's' => push_class(&mut out, JS_SPACE, false, in_class),
                    'S' => push_class(&mut out, JS_SPACE, true, in_class),
                    'b' if in_class => out.push_str(r"\x08"),
                    'b' => out.push_str(&format!("(?:(?<=[{JS_WORD}])(?![{JS_WORD}])|(?<![{JS_WORD}])(?=[{JS_WORD}]))")),
                    'B' => out.push_str(&format!("(?:(?<=[{JS_WORD}])(?=[{JS_WORD}])|(?<![{JS_WORD}])(?![{JS_WORD}]))")),
                    'u' if chars.get(i) == Some(&'{') => {
                        let end = chars[i..].iter().position(|&x| x == '}').ok_or("unclosed \\u{")? + i;
                        let hex: String = chars[i + 1..end].iter().collect();
                        out.push_str(&format!(r"\x{{{hex}}}"));
                        i = end + 1;
                    }
                    'u' => {
                        let hex: String = chars.get(i..i + 4).ok_or("short \\u escape")?.iter().collect();
                        let unit = u32::from_str_radix(&hex, 16).map_err(|_| format!("{source}: bad \\u escape"))?;
                        if (0xD800..0xE000).contains(&unit) {
                            return unsupported("surrogate escape");
                        }
                        out.push_str(&format!(r"\x{{{hex}}}"));
                        i += 4;
                    }
                    'x' => {
                        let hex: String = chars.get(i..i + 2).ok_or("short \\x escape")?.iter().collect();
                        out.push_str(&format!(r"\x{{{hex}}}"));
                        i += 2;
                    }
                    '0' if !chars.get(i).is_some_and(|x| x.is_ascii_digit()) => out.push_str(r"\x00"),
                    'c' => return unsupported("control escape"),
                    'k' => {
                        out.push_str(r"\k");
                    }
                    'p' | 'P' | 'n' | 'r' | 't' | 'f' | 'v' => {
                        if e == 'v' {
                            out.push_str(r"\x0B");
                        } else {
                            out.push('\\');
                            out.push(e);
                        }
                    }
                    '1'..='9' if !in_class => {
                        out.push('\\');
                        out.push(e);
                    }
                    e if e.is_ascii_punctuation() => {
                        out.push('\\');
                        out.push(e);
                    }
                    _ => return unsupported("unknown escape"),
                }
                continue;
            }
            '[' if !in_class => {
                in_class = true;
                class_start = true;
                if chars.get(i + 1) == Some(&']') {
                    return unsupported("empty class");
                }
                if chars.get(i + 1) == Some(&'^') && chars.get(i + 2) == Some(&']') {
                    out.push_str(r"[\s\S]");
                    i += 3;
                    in_class = false;
                    continue;
                }
                out.push('[');
            }
            '^' if in_class && at_class_start => {
                out.push('^');
                class_start = false;
            }
            ']' if in_class => {
                in_class = false;
                out.push(']');
            }
            '[' | '&' | '~' if in_class => {
                out.push('\\');
                out.push(c);
            }
            '-' if in_class && chars.get(i + 1) == Some(&'-') => {
                out.push_str(r"\-");
            }
            '.' if !in_class => out.push_str(&format!("[^{LINE_TERMINATORS}]")),
            '(' if !in_class && chars.get(i + 1) == Some(&'?') && chars.get(i + 2) == Some(&'<') => {
                let next = chars.get(i + 3);
                if next != Some(&'=') && next != Some(&'!') {
                    out.push_str("(?P<");
                    i += 3;
                    continue;
                }
                out.push('(');
            }
            _ => out.push(c),
        }
        i += 1;
    }
    if in_class {
        return unsupported("unclosed class");
    }
    Ok(out)
}

fn push_class(out: &mut String, items: &str, negated: bool, in_class: bool) {
    if in_class {
        if negated {
            out.push_str(&format!("[^{items}]"));
        } else {
            out.push_str(items);
        }
    } else {
        out.push_str(&format!("[{}{items}]", if negated { "^" } else { "" }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn translates_discourse_word_boundaries() {
        let src = r"(?:(?<![\p{L}\p{M}\p{N}\p{Pc}])|(?<=[\u4E00-\u9FFF])|(?=[\u4E00-\u9FFF]))(fu\S*ck)(?:(?![\p{L}\p{M}\p{N}\p{Pc}])|(?=[\u4E00-\u9FFF])|(?<=[\u4E00-\u9FFF]))";
        let re = compile(src, true).unwrap();
        assert!(re.is_match("a FUUCK b").unwrap());
        assert!(!re.is_match("afuck").unwrap());
    }

    #[test]
    fn keeps_javascript_escapes() {
        assert!(compile(r"\w+", false).unwrap().is_match("abc").unwrap());
        assert!(!compile(r"^\w$", false).unwrap().is_match("é").unwrap());
        assert!(compile(r"^\s$", false).unwrap().is_match("\u{FEFF}").unwrap());
        assert!(!compile(r"^.$", false).unwrap().is_match("\r").unwrap());
        assert!(compile(r"[^]", false).unwrap().is_match("\n").unwrap());
        assert!(compile(r"(?<y>\d{4})-\k<y>", false).unwrap().is_match("2020-2020").unwrap());
        assert!(compile(r"\bcat\b", false).unwrap().is_match("a cat!").unwrap());
        assert!(compile(r"[[a]", false).unwrap().is_match("[").unwrap());
    }
}
