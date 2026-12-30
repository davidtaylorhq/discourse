//! pretty-text/sanitizer.ts and allow-lister.ts on top of a port of js-xss 1.0.17.

use super::EngineConfig;
use crate::cache::Cache;
use crate::mdit::utils::{is_js_space, js_trim};
use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::{Arc, LazyLock};

// ------------------------------------------------------------------ xss

pub fn escape_lt_gt(s: &str, out: &mut String) {
    let mut last = 0;
    for i in memchr::memchr2_iter(b'<', b'>', s.as_bytes()) {
        out.push_str(&s[last..i]);
        out.push_str(if s.as_bytes()[i] == b'<' { "&lt;" } else { "&gt;" });
        last = i + 1;
    }
    out.push_str(&s[last..]);
}

pub fn escape_attr_value(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '"' => o.push_str("&quot;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            _ => o.push(c),
        }
    }
    o
}

pub fn attr(name: &str, value: &str) -> String {
    if value.is_empty() {
        name.to_string()
    } else {
        format!("{name}=\"{}\"", escape_attr_value(value))
    }
}

fn space_index(s: &str) -> Option<usize> {
    s.char_indices().find(|(_, c)| is_js_space(*c)).map(|(i, _)| i)
}

fn get_tag_name(html: &str) -> String {
    let name = match space_index(html) {
        None => {
            let mut e = html.len();
            if let Some(c) = html.chars().next_back() {
                e -= c.len_utf8();
            }
            let s = html.chars().next().map(|c| c.len_utf8()).unwrap_or(0);
            if s <= e {
                &html[s..e]
            } else {
                ""
            }
        }
        Some(i) => {
            let sp = html[i..].chars().next().unwrap().len_utf8();
            &html[1..i + sp]
        }
    };
    let mut t = js_trim(name).to_lowercase();
    if t.starts_with('/') {
        t.remove(0);
    }
    if t.ends_with('/') {
        t.pop();
    }
    t
}

/// `parseTag`; `on_tag(position, tag, html, closing, out)` appends to `out`.
pub fn parse_tag(html: &str, mut on_tag: impl FnMut(usize, &str, &str, bool, &mut String)) -> String {
    let mut ret = String::with_capacity(html.len() + 16);
    let b = html.as_bytes();
    let len = b.len();
    let mut last_pos = 0;
    let mut tag_start: Option<usize> = None;
    let mut quote_start: Option<u8> = None;
    let mut pos = 0;
    while pos < len {
        let Some(ts) = tag_start else {
            let Some(i) = memchr::memchr(b'<', &b[pos..]) else { break };
            tag_start = Some(pos + i);
            pos += i + 1;
            continue;
        };
        let c = b[pos];
        let width = if c < 0x80 { 1 } else { html[pos..].chars().next().map_or(1, char::len_utf8) };
        let next = pos + width;
        if let Some(q) = quote_start {
            if c == q {
                quote_start = None;
            }
            pos = next;
            continue;
        }
        if c == b'<' {
            escape_lt_gt(&html[last_pos..pos], &mut ret);
            tag_start = Some(pos);
            last_pos = pos;
            pos = next;
            continue;
        }
        if c == b'>' || next == len {
            escape_lt_gt(&html[last_pos..ts], &mut ret);
            let cur = &html[ts..next];
            let name = get_tag_name(cur);
            let closing = cur.starts_with("</");
            let p = ret.len();
            on_tag(p, &name, cur, closing, &mut ret);
            last_pos = next;
            tag_start = None;
            pos = next;
            continue;
        }
        if c == b'"' || c == b'\'' {
            for ic in html[..pos].chars().rev() {
                if ic == '=' {
                    quote_start = Some(c);
                    break;
                }
                if !is_js_space(ic) {
                    break;
                }
            }
        }
        pos = next;
    }
    if last_pos < len {
        escape_lt_gt(&html[last_pos..], &mut ret);
    }
    ret
}

fn illegal_attr_char(c: char) -> bool {
    !(c.is_ascii_alphanumeric() || matches!(c, '\\' | '_' | ':' | '.' | '-'))
}

/// A character of attribute HTML: a byte when the HTML is ASCII, else a `char`.
trait Unit: Copy + PartialEq {
    const SPACE: Self;
    fn ch(self) -> char;
}

impl Unit for u8 {
    const SPACE: u8 = b' ';
    #[inline]
    fn ch(self) -> char {
        self as char
    }
}

impl Unit for char {
    const SPACE: char = ' ';
    #[inline]
    fn ch(self) -> char {
        self
    }
}

fn strip_quote_wrap<C: Unit>(t: &[C]) -> &[C] {
    let (first, last) = match (t.first(), t.last()) {
        (Some(f), Some(l)) => (f.ch(), l.ch()),
        _ => return t,
    };
    if (first == '"' && last == '"') || (first == '\'' && last == '\'') {
        if t.len() >= 2 {
            &t[1..t.len() - 1]
        } else {
            &[]
        }
    } else {
        t
    }
}

fn trim_chars<C: Unit>(t: &[C]) -> &[C] {
    let mut s = 0;
    let mut e = t.len();
    while s < e && is_js_space(t[s].ch()) {
        s += 1;
    }
    while e > s && is_js_space(t[e - 1].ch()) {
        e -= 1;
    }
    &t[s..e]
}

/// `parseAttr`
pub fn parse_attr(html: &str, on_attr: impl FnMut(&str, &str) -> Option<String>) -> String {
    let mut out = String::new();
    if html.is_ascii() {
        parse_attr_in(&mut html.as_bytes().to_vec(), on_attr, &mut out);
    } else {
        parse_attr_in(&mut html.chars().collect::<Vec<char>>(), on_attr, &mut out);
    }
    js_trim(&out).to_string()
}

fn parse_attr_in<C: Unit>(h: &mut [C], mut on_attr: impl FnMut(&str, &str) -> Option<String>, out: &mut String) {
    let len = h.len();
    let mut last_pos = 0usize;
    let mut last_mark: Option<usize> = None;
    let mut normalized = false;
    let mut tmp_name: Option<(usize, usize)> = None;
    let mut add = |name: &[C], value: &[C]| {
        let name: String = trim_chars(name).iter().map(|c| c.ch()).filter(|c| !illegal_attr_char(*c)).collect::<String>().to_lowercase();
        if name.is_empty() {
            return;
        }
        let value: String = value.iter().map(|c| c.ch()).collect();
        if let Some(r) = on_attr(&name, &value) {
            if !r.is_empty() {
                if !out.is_empty() {
                    out.push(' ');
                }
                out.push_str(&r);
            }
        }
    };
    let mut i = 0usize;
    while i < len {
        let c = h[i].ch();
        if tmp_name.is_none() && c == '=' {
            tmp_name = Some((last_pos, i));
            last_pos = i + 1;
            last_mark = if last_pos < len && (h[last_pos].ch() == '"' || h[last_pos].ch() == '\'') {
                Some(last_pos)
            } else {
                let mut r = None;
                for (k, ch) in h.iter().enumerate().skip(i + 1) {
                    let ch = ch.ch();
                    if ch == ' ' {
                        continue;
                    }
                    r = if ch == '\'' || ch == '"' { Some(k) } else { Some(usize::MAX) };
                    break;
                }
                r
            };
            i += 1;
            continue;
        }
        if tmp_name.is_some() && Some(i) == last_mark {
            match h[i + 1..].iter().position(|x| *x == h[i]).map(|p| p + i + 1) {
                None => break,
                Some(j) => {
                    let (ns, ne) = tmp_name.take().unwrap();
                    add(&h[ns..ne], trim_chars(&h[i + 1..j]));
                    i = j + 1;
                    last_pos = i;
                    continue;
                }
            }
        }
        if is_js_space(c) {
            if !normalized {
                for ch in h.iter_mut() {
                    if is_js_space(ch.ch()) {
                        *ch = C::SPACE;
                    }
                }
                normalized = true;
            }
            if tmp_name.is_none() {
                // findNextEqual
                let mut res: Option<isize> = None;
                for (k, ch) in h.iter().enumerate().skip(i) {
                    let ch = ch.ch();
                    if ch == ' ' {
                        continue;
                    }
                    res = Some(if ch == '=' { k as isize } else { -1 });
                    break;
                }
                match res {
                    Some(-1) => {
                        add(trim_chars(&h[last_pos..i]), &[]);
                        last_pos = i + 1;
                        i += 1;
                        continue;
                    }
                    Some(j) => {
                        i = j as usize;
                        continue;
                    }
                    // `undefined - 1` is NaN, which ends the loop.
                    None => break,
                }
            } else {
                // findBeforeEqual
                let mut res: Option<isize> = None;
                let mut k = i as isize - 1;
                while k > 0 {
                    let ch = h[k as usize].ch();
                    if ch == ' ' {
                        k -= 1;
                        continue;
                    }
                    res = Some(if ch == '=' { k } else { -1 });
                    break;
                }
                if res == Some(-1) {
                    let (ns, ne) = tmp_name.take().unwrap();
                    add(&h[ns..ne], strip_quote_wrap(trim_chars(&h[last_pos..i])));
                    last_pos = i + 1;
                }
                i += 1;
                continue;
            }
        }
        i += 1;
    }
    if last_pos < len {
        match tmp_name.take() {
            None => add(&h[last_pos..], &[]),
            Some((ns, ne)) => add(&h[ns..ne], strip_quote_wrap(trim_chars(&h[last_pos..]))),
        }
    }
}

/// `getAttrs`: (attribute html, self-closing)
pub fn get_attrs(html: &str) -> (&str, bool) {
    match space_index(html) {
        None => {
            let b = html.as_bytes();
            ("", b.len() >= 2 && b[b.len() - 2] == b'/')
        }
        Some(i) => {
            let sp = html[i..].chars().next().unwrap().len_utf8();
            let mut e = html.len();
            if let Some(c) = html.chars().next_back() {
                e -= c.len_utf8();
            }
            let inner = if i + sp <= e { js_trim(&html[i + sp..e]) } else { "" };
            if let Some(stripped) = inner.strip_suffix('/') {
                (js_trim(stripped), true)
            } else {
                (inner, false)
            }
        }
    }
}

pub fn strip_comment_tag(html: &str) -> Cow<'_, str> {
    if !html.contains("<!--") {
        return html.into();
    }
    let mut out = String::with_capacity(html.len());
    let mut last = 0;
    while last < html.len() {
        let Some(i) = html[last..].find("<!--").map(|x| x + last) else {
            out.push_str(&html[last..]);
            break;
        };
        out.push_str(&html[last..i]);
        let Some(j) = html[i..].find("-->").map(|x| x + i) else { break };
        last = j + 3;
    }
    out.into()
}

// ----------------------------------------------------------- allow list

const DEFAULT_LIST: &[&str] = &[
    "a.anchor",
    "a.attachment",
    "a.hashtag",
    "a.mention",
    "a.mention-group",
    "a.onebox",
    "a.inline-onebox",
    "a.inline-onebox-loading",
    "a[class=inline-onebox --gh-status-draft]",
    "a[class=inline-onebox --gh-status-open]",
    "a[class=inline-onebox --gh-status-approved]",
    "a[class=inline-onebox --gh-status-changes_requested]",
    "a[class=inline-onebox --gh-status-merged]",
    "a[class=inline-onebox --gh-status-closed]",
    "a[data-bbcode]",
    "a[data-word]",
    "a[name]",
    "a[rel=nofollow]",
    "a[rel=ugc]",
    "a[target=_blank]",
    "a[title]",
    "abbr[title]",
    "aside.quote",
    "aside[data-*]",
    "audio",
    "audio[controls]",
    "audio[preload]",
    "b",
    "big",
    "blockquote",
    "br",
    "code",
    "dd",
    "del",
    "details.moderation-guideline",
    "div",
    "div.quote-controls",
    "div.title",
    "div[align]",
    "div[lang]",
    "div[data-*]",
    "div[dir]",
    "dl",
    "dt",
    "em",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "hr",
    "i",
    "iframe",
    "iframe[frameborder]",
    "iframe[height]",
    "iframe[marginheight]",
    "iframe[marginwidth]",
    "iframe[width]",
    "iframe[allowfullscreen]",
    "iframe[allow]",
    "img[alt]",
    "img[role]",
    "img[height]",
    "img[title]",
    "img[width]",
    "img[data-thumbnail]",
    "ins",
    "kbd",
    "li",
    "mark",
    "ol",
    "ol[reversed]",
    "ol[start]",
    "ol[type]",
    "p",
    "p[lang]",
    "picture",
    "pre",
    "s",
    "small",
    "span[lang]",
    "span.excerpt",
    "div.excerpt",
    "div.video-container",
    "div.video-placeholder-container",
    "div.onebox-placeholder-container",
    "span.placeholder-icon video",
    "span.hashtag",
    "span.mention",
    "strike",
    "strong",
    "sub",
    "summary",
    "sup",
    "source[data-orig-src]",
    "source[type]",
    "track",
    "track[default]",
    "track[label]",
    "track[kind]",
    "track[srclang]",
    "ul",
    "video",
    "video[controls]",
    "video[controlslist]",
    "video[crossorigin]",
    "video[height]",
    "video[loop]",
    "video[muted]",
    "video[playsinline]",
    "video[poster]",
    "video[preload]",
    "video[width]",
    "ruby",
    "ruby[lang]",
    "rb",
    "rb[lang]",
    "rp",
    "rt",
    "rt[lang]",
];

const AI_BADGE: &[&str] = &["span.ai-badge", "span[data-ai-label]", "span[title]"];

/// Feature allow lists, in feature setup order, by the bit that turns each on.
const FEATURE_LISTS: &[(u32, &[&str])] = &[
    (UPLOADS, &["img[data-orig-src]", "img[data-base62-sha1]", "a[data-orig-href]"]),
    (UPLOADS_PREVIEW, &["img.resizable"]),
    (TABLE, &["table", "tbody", "thead", "tr", "th", "th[colspan]", "th[rowspan]", "td", "td[colspan]", "td[rowspan]", "div.md-table"]),
    (QUOTES, &["img[class=avatar]", "img[loading=lazy]", "blockquote[data-ai-generated=true]"]),
    (QUOTES, AI_BADGE),
    (IMAGE_GRID, &["div.d-image-grid", "div.d-image-grid[data-mode]"]),
    (IMAGE_CONTROLS_PREVIEW, &["img[data-image-index]", "img[data-image-run]", "img[data-scale]"]),
    (
        HASHTAGS,
        &[
            "a.hashtag-cooked",
            "span.hashtag-raw",
            "span.hashtag-icon-placeholder",
            "svg[class=fa d-icon d-icon-square-full svg-icon svg-node]",
            "use[href=#square-full]",
            "a[data-type]",
            "a[data-slug]",
            "a[data-ref]",
            "a[data-id]",
            "a[data-style-type]",
            "a[data-icon]",
            "a[data-emoji]",
        ],
    ),
    (
        EMOJI,
        &[
            "img[class=emoji]",
            "img[class=emoji emoji-custom]",
            "img[class=emoji emoji-custom only-emoji]",
            "img[class=emoji only-emoji]",
            "img[loading=lazy]",
            "img[width=20]",
            "img[height=20]",
        ],
    ),
    (D_WRAP, &["div.d-wrap", "span.d-wrap", "span[data-*]"]),
    (CODE, &["pre[data-code-*]"]),
    (CODE, AI_BADGE),
    (BBCODE_INLINE, &["span.bbcode-b", "span.bbcode-i", "span.bbcode-u", "span.bbcode-s"]),
    (ANCHOR, &["a[aria-label]"]),
];

const DEFAULT: u32 = 1;
const UPLOADS: u32 = 1 << 1;
const UPLOADS_PREVIEW: u32 = 1 << 2;
const TABLE: u32 = 1 << 3;
const QUOTES: u32 = 1 << 4;
const IMAGE_GRID: u32 = 1 << 5;
const HASHTAGS: u32 = 1 << 6;
const EMOJI: u32 = 1 << 7;
const D_WRAP: u32 = 1 << 8;
const CODE: u32 = 1 << 9;
const BBCODE_INLINE: u32 = 1 << 10;
const ANCHOR: u32 = 1 << 11;
const IMAGE_CONTROLS_PREVIEW: u32 = 1 << 12;

/// Allowed tags and attributes; each tag, attribute and value carries the mask of the lists that allow it.
#[derive(Default)]
struct Rules {
    tags: HashMap<String, TagRules>,
}

#[derive(Default)]
struct TagRules {
    mask: u32,
    /// attr -> (value, mask); the value `*` allows any value.
    attrs: Vec<(String, Vec<(String, u32)>)>,
}

impl Rules {
    /// Adds `list` under `bit`, parsing entries like `tag.class` and `tag[attr=value]`.
    fn add(&mut self, list: &[&str], bit: u32) {
        for entry in list {
            let mut parts = entry.split('.');
            let tag_with_attr = parts.next().unwrap();
            let (tagname, rest) = match tag_with_attr.find('[') {
                Some(0) => continue,
                Some(i) => (&tag_with_attr[..i], Some(&tag_with_attr[i..])),
                None => (tag_with_attr, None),
            };
            let t = match self.tags.get_mut(tagname) {
                Some(t) => t,
                None => self.tags.entry(tagname.to_string()).or_default(),
            };
            t.mask |= bit;
            for class in parts {
                t.allow("class", class, bit);
            }
            // `\[([^=]+)(=(.*))?\]`
            if let Some(r) = rest {
                if let Some(close) = r.rfind(']') {
                    let inner = &r[1..close];
                    let (an, val) = match inner.find('=') {
                        Some(0) => continue,
                        Some(eq) => (&inner[..eq], Some(&inner[eq + 1..])),
                        None => (inner, None),
                    };
                    if an.is_empty() {
                        continue;
                    }
                    t.allow(an, val.filter(|v| !v.is_empty()).unwrap_or("*"), bit);
                }
            }
        }
    }
}

impl TagRules {
    fn allow(&mut self, name: &str, value: &str, bit: u32) {
        let i = match self.attrs.iter().position(|(n, _)| n == name) {
            Some(i) => i,
            None => {
                self.attrs.push((name.to_string(), Vec::new()));
                self.attrs.len() - 1
            }
        };
        let values = &mut self.attrs[i].1;
        match values.iter_mut().find(|(v, _)| *v == value) {
            Some(e) => e.1 |= bit,
            None => values.push((value.to_string(), bit)),
        }
    }
}

/// Every core allow list, parsed once.
static CORE_RULES: LazyLock<Rules> = LazyLock::new(|| {
    let mut r = Rules::default();
    r.add(DEFAULT_LIST, DEFAULT);
    for (bit, list) in FEATURE_LISTS {
        r.add(list, *bit);
    }
    r
});

pub struct AllowList {
    /// The core lists that are on.
    mask: u32,
    /// Extension entries, all under `DEFAULT`.
    ext: Option<Rules>,
    custom_table: bool,
    custom_quote: bool,
    custom_code: bool,
    /// Regular expressions, compiled on first use.
    href_matchers: Vec<String>,
    iframes: Vec<String>,
}

impl AllowList {
    pub fn new(cfg: &EngineConfig) -> AllowList {
        let on = |name: &str| cfg.features.on(name);
        let bits = [
            (on("upload-protocol"), UPLOADS),
            (on("upload-protocol") && cfg.previewing, UPLOADS_PREVIEW),
            (on("table"), TABLE),
            (on("quotes"), QUOTES),
            (on("image-grid"), IMAGE_GRID),
            (on("image-controls") && cfg.previewing, IMAGE_CONTROLS_PREVIEW),
            (on("hashtag-autocomplete"), HASHTAGS),
            (cfg.emoji, EMOJI),
            (on("d-wrap"), D_WRAP),
            (on("code"), CODE),
            (on("bbcode-inline"), BBCODE_INLINE),
            (!cfg.previewing && on("anchor"), ANCHOR),
        ];
        let mask = bits.iter().filter(|(b, _)| *b).fold(DEFAULT, |m, (_, bit)| m | bit);
        let mut a = AllowList {
            mask,
            ext: None,
            custom_table: on("table"),
            custom_quote: on("quotes"),
            custom_code: on("code"),
            href_matchers: Vec::new(),
            iframes: Vec::new(),
        };
        if !cfg.allowed_href_schemes.is_empty() {
            let alt = cfg.allowed_href_schemes.join("|");
            a.href_matchers.push(format!(r"(?i)^({alt})://[A-Za-z0-9_.\-]+"));
            if cfg.allowed_href_schemes.iter().any(|s| s == "tel") {
                a.href_matchers.push(r"(?i)^tel://\+?[A-Za-z0-9_.\-]+".to_string());
            }
        }
        for i in &cfg.allowed_iframes {
            let mut re = String::from("(?i)^");
            for c in i.chars() {
                match c {
                    '*' => re.push_str(r"[^/?#\\]+"),
                    '.' | '+' | '?' | '^' | '$' | '{' | '}' | '(' | ')' | '|' | '[' | ']' | '\\' => {
                        re.push('\\');
                        re.push(c);
                    }
                    _ => re.push(c),
                }
            }
            re.push_str("(?s:.*)$");
            a.iframes.push(re);
        }
        a
    }

    /// Adds extension allow-list entries after core's.
    pub fn extend(&mut self, list: &[String]) {
        if list.is_empty() {
            return;
        }
        let v: Vec<&str> = list.iter().map(|s| s.as_str()).collect();
        self.ext.get_or_insert_with(Rules::default).add(&v, DEFAULT);
    }

    pub fn allows_tag(&self, tag: &str) -> bool {
        CORE_RULES.tags.get(tag).is_some_and(|t| t.mask & self.mask != 0) || self.ext.as_ref().is_some_and(|e| e.tags.contains_key(tag))
    }

    /// Whether `f(attr, value)` holds for an allowed attribute and value of `tag`.
    fn any_attr(&self, tag: &str, f: impl Fn(&str, &str) -> bool) -> bool {
        let core = CORE_RULES.tags.get(tag).into_iter().map(|t| (t, self.mask));
        let ext = self.ext.as_ref().and_then(|e| e.tags.get(tag)).into_iter().map(|t| (t, u32::MAX));
        core.chain(ext).any(|(t, mask)| t.attrs.iter().any(|(n, vals)| vals.iter().any(|(v, m)| m & mask != 0 && f(n, v))))
    }

    fn href_allowed(&self, href: &str) -> Option<String> {
        let href = href.replace('\'', "%27");
        let w = |c: u8| c.is_ascii_alphanumeric() || c == b'_' || c == b'.' || c == b'-';
        let b = href.as_bytes();
        let lower = href.get(..8.min(href.len())).map(|s| s.to_ascii_lowercase()).unwrap_or_default();
        let after = if lower.starts_with("https://") {
            Some(8)
        } else if lower.starts_with("http://") {
            Some(7)
        } else if href.starts_with("//") {
            Some(2)
        } else {
            None
        };
        if let Some(p) = after {
            if b.len() > p && w(b[p]) {
                return Some(href);
            }
        }
        if (b.first() == Some(&b'/') || b.first() == Some(&b'#')) && b.len() > 1 && w(b[1]) {
            return Some(href);
        }
        if b.len() > 7 && b[..7].eq_ignore_ascii_case(b"mailto:") && (w(b[7]) || b[7] == b'@') {
            return Some(href);
        }
        if self.href_matchers.iter().any(|r| cached_is_match(r, &href)) {
            return Some(href);
        }
        None
    }

    fn is_allow_listed_attr(&self, tag: &str, name: &str, value: &str) -> bool {
        let value_ok = |v: &str| v == "*" || v == value;
        if self.any_attr(tag, |n, v| n == name && value_ok(v)) {
            return true;
        }
        if name.contains("data-html-") || !name.starts_with("data-") {
            return false;
        }
        if self.any_attr(tag, |n, _| n == "data-*") {
            return true;
        }
        self.any_attr(tag, |k, v| {
            let ok = match k.strip_suffix('*') {
                Some(prefix) => {
                    name.starts_with(prefix) && name[prefix.len()..].bytes().next().map(|c| c.is_ascii_alphanumeric() || c == b'_').unwrap_or(false)
                }
                None => name.starts_with(k),
            };
            ok && value_ok(v)
        })
    }

    fn iframe_ok(&self, value: &str) -> bool {
        let Some(decoded) = decode_uri_component(value) else { return false };
        let unsafe_src = value.contains(['\t', '\n', '\r']) || has_unsafe_entity(value);
        if unsafe_src || has_dot_segment(&decoded) {
            return false;
        }
        self.iframes.iter().any(|r| cached_is_match(r, &decoded) && cached_is_match(r, value))
    }

    fn custom_ok(&self, tag: &str, name: &str, value: &str) -> bool {
        let tail_ok = |g: &str| !g.is_empty() && !g.chars().any(|c| is_js_space(c) || c == '&');
        (self.custom_table && (tag == "th" || tag == "td") && name == "style" && matches!(value, "text-align:right" | "text-align:left" | "text-align:center"))
            || (self.custom_quote
                && tag == "aside"
                && name == "class"
                && (value == "quote no-group" || value.strip_prefix("quote group-").is_some_and(tail_ok)))
            || (self.custom_code && tag == "code" && name == "class" && value.strip_prefix("lang-").is_some_and(tail_ok))
    }

    fn on_ignore_tag_attr(&self, tag: &str, name: &str, value: &str) -> Option<String> {
        if !self.allows_tag(tag) {
            return None;
        }
        if self.is_allow_listed_attr(tag, name, value)
            || (tag == "a" && name == "href" && self.href_allowed(value).is_some())
            || (tag == "iframe" && name == "src" && self.iframe_ok(value))
        {
            return Some(attr(name, value));
        }
        let media = matches!((tag, name), ("img", "src") | ("source", "src") | ("source", "srcset") | ("track", "src"));
        if media {
            if value.starts_with("data:image") {
                return Some(attr(name, value));
            }
            if name == "srcset" {
                let parts: Vec<String> = value
                    .split(',')
                    .map(|v| {
                        let mut it = v.splitn(3, ' ');
                        let src = it.next().unwrap_or("");
                        let d = it.next();
                        match self.href_allowed(src) {
                            Some(a) => match d {
                                Some(d) if !d.is_empty() => format!("{a} {d}"),
                                _ => a,
                            },
                            None => String::new(),
                        }
                    })
                    .collect();
                return Some(attr(name, &parts.join(",")));
            }
            return Some(attr(name, &self.href_allowed(value).unwrap_or_default()));
        }
        if tag == "iframe" && name == "src" {
            return None;
        }
        if tag == "video" && name == "autoplay" {
            return Some("autoplay muted".into());
        }
        if matches!(tag, "h1" | "h2" | "h3" | "h4" | "h5" | "h6")
            && value.strip_prefix("heading--").map(|r| !r.is_empty() && r.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')).unwrap_or(false)
        {
            return Some(attr(name, value));
        }
        if self.custom_ok(tag, name, value) {
            return Some(attr(name, value));
        }
        None
    }
}

fn has_unsafe_entity(v: &str) -> bool {
    // `&(?:#|(?!amp;)\w+;)`
    let b = v.as_bytes();
    for (i, &c) in b.iter().enumerate() {
        if c != b'&' {
            continue;
        }
        if b.get(i + 1) == Some(&b'#') {
            return true;
        }
        if v[i + 1..].starts_with("amp;") {
            continue;
        }
        let mut j = i + 1;
        while j < b.len() && (b[j].is_ascii_alphanumeric() || b[j] == b'_') {
            j += 1;
        }
        if j > i + 1 && b.get(j) == Some(&b';') {
            return true;
        }
    }
    false
}

fn has_dot_segment(d: &str) -> bool {
    // `[\/\\]\.+(?:[\/\\?#]|$)`
    let b = d.as_bytes();
    for i in 0..b.len() {
        if b[i] == b'/' || b[i] == b'\\' {
            let mut j = i + 1;
            while j < b.len() && b[j] == b'.' {
                j += 1;
            }
            if j > i + 1 && (j == b.len() || matches!(b[j], b'/' | b'\\' | b'?' | b'#')) {
                return true;
            }
        }
    }
    false
}

fn decode_uri_component(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let h = s.get(i + 1..i + 3)?;
            out.push(u8::from_str_radix(h, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

// ------------------------------------------------------------ sanitize

fn pre_escape_lt(text: &str) -> Cow<'_, str> {
    // `/<([^A-Za-z\/\!]|$)/g` -> `&lt;$1`
    let b = text.as_bytes();
    let mut out = String::new();
    let mut last = 0;
    let mut from = 0;
    for i in memchr::memchr_iter(b'<', b) {
        // A match takes the next character too, so a `<` there stays as it is.
        if i < from {
            continue;
        }
        let ok = match b.get(i + 1) {
            None => true,
            Some(&c) => !(c.is_ascii_alphabetic() || c == b'/' || c == b'!'),
        };
        if ok {
            out.push_str(&text[last..i]);
            out.push_str("&lt;");
            last = i + 1;
            from = i + 2;
        }
    }
    if last == 0 {
        return text.into();
    }
    out.push_str(&text[last..]);
    out.into()
}

/// Compiles each pattern on first use, since most posts never need it; a pattern that doesn't compile never matches.
fn cached_is_match(pattern: &str, text: &str) -> bool {
    static CACHE: Cache<String, Option<Arc<regex::Regex>>> = Cache::new(256);
    let compiled = CACHE.get(pattern).unwrap_or_else(|| {
        let r = regex::Regex::new(pattern).ok().map(Arc::new);
        CACHE.insert(pattern.to_string(), r.clone());
        r
    });
    compiled.is_some_and(|r| r.is_match(text))
}

/// `/<iframe(?![^>]*\ssrc\s*=)[^>]*>[\s\S]*?(<\/iframe\s*>|$)/gi`, without backtracking.
fn remove_empty_iframes(s: &str) -> Cow<'_, str> {
    let b = s.as_bytes();
    let starts_ci = |i: usize, w: &[u8]| b.len() >= i + w.len() && b[i..i + w.len()].eq_ignore_ascii_case(w);
    let space_at = |i: usize| s.get(i..).and_then(|r| r.chars().next()).filter(|c| is_js_space(*c)).map(|c| c.len_utf8());
    let skip_spaces = |mut i: usize| {
        while let Some(n) = space_at(i) {
            i += n;
        }
        i
    };
    if !memchr::memchr_iter(b'<', b).any(|i| starts_ci(i, b"<iframe")) {
        return s.into();
    }
    let mut out = String::with_capacity(s.len());
    let (mut last, mut p) = (0, 0);
    while p < b.len() {
        if !starts_ci(p, b"<iframe") {
            p += 1;
            continue;
        }
        let Some(gt) = b[p + 7..].iter().position(|&c| c == b'>').map(|g| p + 7 + g) else {
            p += 1;
            continue;
        };
        let has_src = (p + 7..gt).any(|i| space_at(i).is_some_and(|n| starts_ci(i + n, b"src") && b.get(skip_spaces(i + n + 3)) == Some(&b'=')));
        if has_src {
            p += 1;
            continue;
        }
        let mut end = b.len();
        let mut q = gt + 1;
        while q < b.len() {
            if starts_ci(q, b"</iframe") {
                let after = skip_spaces(q + 8);
                if b.get(after) == Some(&b'>') {
                    end = after + 1;
                    break;
                }
            }
            q += 1;
        }
        out.push_str(&s[last..p]);
        last = end;
        p = end;
    }
    out.push_str(&s[last..]);
    out.into()
}

/// Escapes `&` outside entities, turns `&#39;` into `'` and ` />` into `>`, in one pass.
fn finish(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = String::with_capacity(s.len() + 16);
    let mut last = 0;
    for i in memchr::memchr2_iter(b'&', b'/', b) {
        if b[i] == b'/' {
            if i > last && b[i - 1] == b' ' && b.get(i + 1) == Some(&b'>') {
                out.push_str(&s[last..i - 1]);
                out.push('>');
                last = i + 2;
            }
            continue;
        }
        let mut j = i + 1;
        while j < b.len() && (b[j].is_ascii_alphanumeric() || b[j] == b'_' || b[j] == b'#') {
            j += 1;
        }
        if !(j > i + 1 && b.get(j) == Some(&b';')) {
            out.push_str(&s[last..=i]);
            out.push_str("amp;");
            last = i + 1;
        } else if &s[i..=j] == "&#39;" {
            out.push_str(&s[last..i]);
            out.push('\'');
            last = j + 1;
        }
    }
    out.push_str(&s[last..]);
    out
}

pub fn sanitize(text: &str, allow: &AllowList) -> String {
    if text.is_empty() {
        return String::new();
    }
    let text = pre_escape_lt(text);
    let html = strip_comment_tag(&text);

    let mut remove_list: Vec<(usize, usize)> = Vec::new();
    let mut pos_start: Option<usize> = None;
    let out = parse_tag(&html, |position, tag, tag_html, closing, out| {
        if allow.allows_tag(tag) {
            if closing {
                out.push_str("</");
                out.push_str(tag);
                out.push('>');
                return;
            }
            let (ah, self_closing) = get_attrs(tag_html);
            let attrs = parse_attr(ah, |name, value| allow.on_ignore_tag_attr(tag, name, value));
            out.push('<');
            out.push_str(tag);
            if !attrs.is_empty() {
                out.push(' ');
                out.push_str(&attrs);
            }
            if self_closing {
                out.push_str(" /");
            }
            out.push('>');
        } else if tag == "script" || tag == "table" {
            if closing {
                let ret = "[/removed]";
                let start = match pos_start {
                    Some(p) => p,
                    None => position,
                };
                remove_list.push((start, position + ret.len()));
                pos_start = None;
                out.push_str(ret);
            } else {
                // `if (!posStart)` treats a start of 0 as unset.
                if pos_start.unwrap_or(0) == 0 {
                    pos_start = Some(position);
                }
                out.push_str("[removed]");
            }
        }
    });
    let out = if remove_list.is_empty() {
        out
    } else {
        let mut r = String::with_capacity(out.len());
        let mut last = 0;
        for (s, e) in remove_list {
            if s > last {
                r.push_str(&out[last..s.min(out.len())]);
            }
            last = e;
        }
        r.push_str(&out[last.min(out.len())..]);
        r
    };
    finish(&remove_empty_iframes(&out))
}
