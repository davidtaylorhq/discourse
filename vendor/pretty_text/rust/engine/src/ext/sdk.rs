//! What an extension builds its answers with.

use super::{BbcodeMode, BbcodeRule, BbcodeTag, Registration, SettingValue, XLine, XToken};

impl XToken {
    pub fn new(kind: &str, tag: &str, nesting: i8) -> XToken {
        XToken {
            kind: kind.into(),
            tag: tag.into(),
            nesting,
            attrs: Vec::new(),
            content: String::new(),
            markup: String::new(),
            info: String::new(),
            meta: None,
            block: false,
            hidden: false,
            origin: None,
        }
    }

    /// A token as markdown-it's `StateBlock.push` makes it.
    pub fn block(kind: &str, tag: &str, nesting: i8) -> XToken {
        XToken { block: true, ..XToken::new(kind, tag, nesting) }
    }

    pub fn text(content: impl Into<String>) -> XToken {
        XToken { content: content.into(), ..XToken::new("text", "", 0) }
    }

    pub fn with_attr(mut self, name: &str, value: impl Into<String>) -> XToken {
        self.attrs.push((name.into(), value.into()));
        self
    }

    pub fn attr(&self, name: &str) -> Option<&str> {
        self.attrs.iter().find(|(n, _)| n == name).map(|(_, v)| v.as_str())
    }

    pub fn attr_set(&mut self, name: &str, value: impl Into<String>) {
        match self.attrs.iter_mut().find(|(n, _)| n == name) {
            Some(a) => a.1 = value.into(),
            None => self.attrs.push((name.into(), value.into())),
        }
    }
}

impl BbcodeTag {
    pub fn attr(&self, name: &str) -> Option<&str> {
        self.attrs.iter().find(|(n, _)| n == name).map(|(_, v)| v.as_str())
    }
}

impl Registration {
    pub fn new(feature: &str, enabled: bool) -> Registration {
        Registration {
            feature: feature.into(),
            enabled,
            allow_list: Vec::new(),
            bbcode: Vec::new(),
            inline_rules: Vec::new(),
            block_rules: Vec::new(),
            text_rules: Vec::new(),
            render_rules: Vec::new(),
        }
    }

    pub fn allow(mut self, entries: &[&str]) -> Registration {
        self.allow_list.extend(entries.iter().map(|s| s.to_string()));
        self
    }
}

impl BbcodeRule {
    pub fn new(tag: &str, block: bool, mode: BbcodeMode) -> BbcodeRule {
        BbcodeRule { tag: tag.into(), block, mode, track: Vec::new() }
    }
}

impl XLine {
    /// The line without its indent and newline: `src.slice(bMarks + tShift, eMarks)`.
    pub fn text(&self) -> &str {
        let s = self.raw.get(self.shift as usize..).unwrap_or("");
        s.strip_suffix('\n').unwrap_or(s)
    }
}

/// markdown-it's `state.getXLines(begin, end, indent, keepLastLF)`, with `begin` and `end`
/// relative to the first of `lines`.
pub fn get_lines(lines: &[XLine], begin: usize, end: usize, indent: i32, keep_last_lf: bool) -> String {
    let mut out = String::new();
    for line in begin..end.min(lines.len()) {
        let l = &lines[line];
        let b = l.raw.as_bytes();
        let body = if line + 1 < end || keep_last_lf { b.len() } else { b.len() - usize::from(b.last() == Some(&b'\n')) };
        let mut line_indent = 0;
        let mut first = 0;
        while first < body && line_indent < indent {
            match b[first] {
                b' ' => line_indent += 1,
                b'\t' => line_indent += 4 - (line_indent + l.bs_count) % 4,
                _ if first < l.shift as usize => line_indent += 1,
                _ => break,
            }
            first += 1;
        }
        for _ in indent..line_indent {
            out.push(' ');
        }
        out.push_str(&l.raw[first..body]);
    }
    out
}

pub fn setting<'a>(settings: &'a [(&str, SettingValue)], name: &str) -> &'a SettingValue {
    settings.iter().find(|(n, _)| *n == name).map_or(&SettingValue::None, |(_, value)| value)
}

impl SettingValue {
    /// JavaScript truthiness.
    pub fn truthy(&self) -> bool {
        match self {
            SettingValue::Boolean(b) => *b,
            SettingValue::Integer(i) => *i != 0,
            SettingValue::Text(s) => !s.is_empty(),
            SettingValue::None => false,
        }
    }

    pub fn text(&self) -> Option<&str> {
        match self {
            SettingValue::Text(s) => Some(s),
            _ => None,
        }
    }
}
