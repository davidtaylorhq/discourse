//! Discourse core's markdown-it features (`discourse-markdown-it/src/features`)
//! and the engine-level hooks from `engine.js`.

use super::bbcode::{self, BBTag};
use super::{emoji, EngineConfig};
use crate::mdit::block::{BlockRule, StateBlock};
use crate::mdit::core::{replace_all, replace_tokens, StateCore};
use crate::mdit::inline::{self, InlineRule, InlineRule2, StateInline};
use crate::mdit::token::Token;
use crate::mdit::utils::*;
use crate::mdit::{CoreRule, Env, MarkdownIt};
use std::sync::LazyLock;

pub fn mention_regex(unicode: bool) -> &'static regex::Regex {
    static ASCII: LazyLock<regex::Regex> = LazyLock::new(|| build_mention_regex(false));
    static UNICODE: LazyLock<regex::Regex> = LazyLock::new(|| build_mention_regex(true));
    if unicode {
        &UNICODE
    } else {
        &ASCII
    }
}

fn build_mention_regex(unicode: bool) -> regex::Regex {
    if unicode {
        let a = r"\p{Alphabetic}\p{M}\p{Nd}";
        regex::Regex::new(&format!("@([{a}_][{a}._-]{{0,58}}[{a}])|@([{a}_])")).unwrap()
    } else {
        regex::Regex::new(r"@([A-Za-z0-9_][A-Za-z0-9_.\-]{0,58}[A-Za-z0-9])|@([A-Za-z0-9_])").unwrap()
    }
}

static HASHTAG_RE: LazyLock<regex::Regex> = LazyLock::new(|| {
    let c = r"\x{C0}-\x{1FFF}\x{2C00}-\x{D7FF}A-Za-z0-9_";
    regex::Regex::new(&format!("#([{c}:-](?:[{c}:.-]{{0,99}}[{c}:-])?)")).unwrap()
});

/// Installs each enabled feature's rules, the way `registerPlugin` callbacks run for features that are on.
pub fn install(md: &mut MarkdownIt) {
    let on = |md: &MarkdownIt, name: &str| md.discourse.features.on(name);
    let previewing = md.discourse.previewing;
    md.core_rules.push("literalize_upload_labels", literalize_upload_labels, &[]);
    if on(md, "upload-protocol") {
        md.core_rules.push("upload-protocol", upload_protocol, &[]);
    }
    if previewing && on(md, "image-controls") && on(md, "upload-protocol") {
        md.core_rules.after("upload-protocol", "resize-controls", image_controls, &[]);
    }
    if on(md, "text-post-process") {
        md.core_rules.push("text-post-process", text_post_process, &[]);
    }
    if on(md, "table") {
        md.core_rules.after("normalize", "protect_link_pipes", protect_link_pipes, &[]);
        md.core_rules.after("block", "restore_link_pipes", restore_link_pipes, &[]);
    }
    if on(md, "quotes") {
        md.block_rules.before("heading", "ai_blockquote", ai_blockquote as BlockRule, &[]);
    }
    if on(md, "paragraph") {
        md.block_rules.at("paragraph", paragraph, &[]);
    }
    if on(md, "onebox") {
        md.core_rules.after("linkify", "onebox", self::onebox, &[]);
    }
    if on(md, "newline") {
        md.inline_rules.at("newline", inline::newline_leading_space as InlineRule, &[]);
    }
    if on(md, "html-img") {
        md.block_rules.before("html_block", "html_img", html_img, &["fence"]);
    }
    if md.discourse.emoji {
        md.core_rules.push("emoji", emoji_rule, &[]);
    }
    if md.options.typographer && on(md, "custom-typographer-replacements") {
        md.core_rules.at("replacements", replacements as CoreRule, &[]);
    }
    if on(md, "bbcode-inline") {
        md.inline_rules.push("bbcode-inline", bbcode::inline_tokenize, &[]);
        md.inline_rules2.before("balance_pairs", "bbcode-underline-emphasis", bbcode::underline_emphasis as InlineRule2, &[]);
        md.inline_rules2.before("fragments_join", "bbcode-inline", bbcode::inline_post_process as InlineRule2, &[]);
    }
    if on(md, "bbcode-block") {
        md.block_rules.after("fence", "bbcode", bbcode::block_rule, &["paragraph", "reference", "blockquote", "list"]);
    }
    if !md.discourse.censored.is_empty() && on(md, "censored") {
        md.core_rules.push("censored", super::words::censor_rule, &[]);
    }
    if !previewing && on(md, "anchor") {
        md.core_rules.push("anchor", anchor, &[]);
    }
    if !md.discourse.watched.is_empty() && on(md, "watched-words") {
        md.core_rules.push("watched-words", super::words::watched_rule, &[]);
    }
}

// ------------------------------------------------------------ text replace

fn is_html_link_open(c: &str) -> bool {
    let b = c.as_bytes();
    if b.len() < 3 || !b[..2].eq_ignore_ascii_case(b"<a") {
        return false;
    }
    if b[2] == b'>' {
        return true;
    }
    let Some(ws) = c[2..].chars().next() else { return false };
    if !is_js_space(ws) {
        return false;
    }
    let rest = &c[2 + ws.len_utf8()..];
    for ch in rest.chars() {
        if ch == '>' {
            return true;
        }
        if matches!(ch, '\n' | '\r' | '\u{2028}' | '\u{2029}') {
            return false;
        }
    }
    false
}

/// pretty-text/text-replace.ts
fn text_replace(state: &mut StateCore, skip_all_links: bool, mut cb: impl FnMut(&str, &MarkdownIt, &mut Env) -> Option<Vec<Token>>) {
    let md = state.md;
    let mut link_level: i32 = 0;
    for j in 0..state.tokens.len() {
        if !state.tokens[j].is("inline") {
            continue;
        }
        let Some(tokens) = state.tokens[j].children.take() else { continue };
        let mut replacements = Vec::new();
        let mut i = tokens.len();
        while i > 0 {
            i -= 1;
            let t = &tokens[i];
            if skip_all_links {
                if t.is("link_open") || t.is("link_close") {
                    link_level -= t.nesting as i32;
                } else if t.is("html_inline") {
                    let head = t.content.get(..2).map(|s| s.eq_ignore_ascii_case("<a")).unwrap_or(false);
                    if head {
                        if is_html_link_open(&t.content) {
                            link_level += 1;
                        }
                    } else if t.content.get(..4).map(|s| s.eq_ignore_ascii_case("</a>")).unwrap_or(false) {
                        link_level -= 1;
                    }
                }
            } else if (t.is("link_open") || t.is("link_close")) && t.info == "auto" {
                link_level -= t.nesting as i32;
            }
            if tokens[i].is("text") && link_level == 0 {
                if let Some(split) = cb(&tokens[i].content, md, state.env) {
                    replacements.push((i, split));
                }
            }
        }
        state.tokens[j].children = Some(replace_tokens(tokens, replacements));
    }
}

fn allowed_boundary(code: u32) -> bool {
    is_white_space(code) || is_punct_code(code)
}

fn has_allowed_boundaries(content: &str, start: usize, end: usize) -> bool {
    if start > 0 && !allowed_boundary(unit_before(content, start)) {
        return false;
    }
    if end < content.len() && !allowed_boundary(unit_at(content, end)) {
        return false;
    }
    true
}

/// A matcher's next match, kept while a search moves forward.
enum Next<T> {
    Unknown,
    Found(T),
    Never,
}

impl<T> Next<T> {
    fn at(&mut self, search: usize, start: impl Fn(&T) -> usize, find: impl FnOnce() -> Option<T>) -> Option<&T> {
        let stale = match self {
            Next::Unknown => true,
            Next::Found(m) => start(m) < search,
            Next::Never => false,
        };
        if stale {
            *self = find().map_or(Next::Never, Next::Found);
        }
        match self {
            Next::Found(m) => Some(m),
            _ => None,
        }
    }
}

/// The next hashtag at or after `from` that doesn't follow a slash.
fn next_hashtag(content: &str, mut from: usize) -> Option<regex::Captures<'_>> {
    loop {
        let c = HASHTAG_RE.captures_at(content, from)?;
        let s = c.get(0).unwrap().start();
        if s == 0 || content.as_bytes()[s - 1] != b'/' {
            return Some(c);
        }
        from = s + 1;
    }
}

fn text_post_process(state: &mut StateCore) {
    let cfg = &state.md.discourse;
    let mentions = cfg.mentions;
    text_replace(state, true, |content, md, _env| {
        let cfg = &md.discourse;
        let has_ext = !md.ext.text.is_empty();
        if !has_ext && !content.contains('@') && !content.contains('#') {
            return None;
        }
        let mut result: Option<Vec<Token>> = None;
        let mut pos = 0;
        let mut search = 0;
        // Each matcher's next match stays valid until the search passes its start.
        let mut mention = Next::Unknown;
        let mut hashtag = Next::Unknown;
        let mut ext: Vec<Next<regex::Match>> = md.ext.text.iter().map(|_| Next::Unknown).collect();
        loop {
            if search > content.len() {
                break;
            }
            let m1 = mention.at(
                search,
                |c: &regex::Captures| c.get(0).unwrap().start(),
                || if mentions { cfg.mention_re.captures_at(content, search) } else { None },
            );
            let m2 = hashtag.at(search, |c: &regex::Captures| c.get(0).unwrap().start(), || if cfg.hashtags { next_hashtag(content, search) } else { None });
            // Extension rules come after mentions and hashtags in the combined matcher.
            let mut m3: Option<(usize, usize, usize)> = None;
            for (k, (r, next)) in md.ext.text.iter().zip(&mut ext).enumerate() {
                if let Some(m) = next.at(search, |m| m.start(), || r.re.find_at(content, search)) {
                    if m3.is_none_or(|(s, _, _)| m.start() < s) {
                        m3 = Some((m.start(), m.end(), k));
                    }
                }
            }
            let core_start = match (m1, m2) {
                (None, None) => None,
                (Some(a), None) => Some(a.get(0).unwrap().start()),
                (None, Some(b)) => Some(b.get(0).unwrap().start()),
                (Some(a), Some(b)) => Some(a.get(0).unwrap().start().min(b.get(0).unwrap().start())),
            };
            if let Some((s, e, k)) = m3.filter(|(s, _, _)| core_start.is_none_or(|c| *s < c)) {
                search = if e > s { e } else { e + 1 };
                if !has_allowed_boundaries(content, s, e) {
                    continue;
                }
                let res = result.get_or_insert_with(Vec::new);
                if s > pos {
                    res.push(Token::text(&content[pos..s]));
                }
                crate::ext::text_match(md, k, &content[s..e], res);
                pos = e;
                continue;
            }
            let use_mention = match (m1, m2) {
                (None, None) => break,
                (Some(_), None) => true,
                (None, Some(_)) => false,
                (Some(a), Some(b)) => a.get(0).unwrap().start() <= b.get(0).unwrap().start(),
            };
            let (start, end) = if use_mention {
                let m = m1.unwrap().get(0).unwrap();
                (m.start(), m.end())
            } else {
                let m = m2.unwrap().get(0).unwrap();
                (m.start(), m.end())
            };
            search = end;
            if !has_allowed_boundaries(content, start, end) {
                continue;
            }
            let res = result.get_or_insert_with(Vec::new);
            if start > pos {
                res.push(Token::text(&content[pos..start]));
            }
            if use_mention {
                let c = m1.unwrap();
                let name = c.get(1).or_else(|| c.get(2)).unwrap().as_str();
                let mut t = Token::new("mention_open", "span", 1);
                t.attrs = vec![("class".into(), "mention".into())];
                res.push(t);
                res.push(Token::text(format!("@{name}")));
                res.push(Token::new("mention_close", "span", -1));
            } else {
                let c = m2.unwrap();
                add_hashtag(res, c.get(0).unwrap().as_str(), c.get(1).unwrap().as_str(), cfg);
            }
            pos = end;
        }
        if let Some(r) = result.as_mut() {
            if pos < content.len() {
                r.push(Token::text(&content[pos..]));
            }
        }
        result
    });
}

fn add_hashtag(buf: &mut Vec<Token>, whole: &str, slug: &str, cfg: &EngineConfig) {
    if let Some(r) = cfg.host.hashtag_lookup(slug) {
        let mut t = Token::new("link_open", "a", 1);
        t.attrs = vec![
            ("class".into(), "hashtag-cooked".into()),
            ("href".into(), r.relative_url.clone()),
            ("data-type".into(), r.r#type.clone()),
            ("data-slug".into(), r.slug.clone()),
            ("data-id".into(), r.id.clone()),
        ];
        if let Some(st) = &r.style_type {
            t.attrs.push(("data-style-type".into(), st.clone()));
            if st == "emoji" {
                if let Some(e) = &r.emoji {
                    t.attrs.push(("data-emoji".into(), e.clone()));
                }
            }
            if st == "icon" {
                if let Some(i) = &r.icon {
                    t.attrs.push(("data-icon".into(), i.clone()));
                }
            }
        }
        if r.slug != r.r#ref {
            t.attrs.push(("data-ref".into(), r.r#ref.clone()));
        }
        buf.push(t);
        let mut s = Token::new("span_open", "span", 1);
        s.attrs = vec![("class".into(), "hashtag-icon-placeholder".into())];
        buf.push(s);
        let mut s = Token::new("svg_open", "svg", 1);
        s.attrs = vec![("class".into(), "fa d-icon d-icon-square-full svg-icon svg-node".into())];
        buf.push(s);
        let mut s = Token::new("use_open", "use", 1);
        s.attrs = vec![("href".into(), "#square-full".into())];
        buf.push(s);
        buf.push(Token::new("use_close", "use", -1));
        buf.push(Token::new("svg_close", "svg", -1));
        buf.push(Token::new("span_close", "span", -1));
        buf.push(Token::new("span_open", "span", 1));
        buf.push(Token::text(r.text.clone()));
        buf.push(Token::new("span_close", "span", -1));
        buf.push(Token::new("link_close", "a", -1));
    } else {
        let mut t = Token::new("span_open", "span", 1);
        t.attrs = vec![("class".into(), "hashtag-raw".into())];
        buf.push(t);
        buf.push(Token::text(whole));
        buf.push(Token::new("span_close", "span", -1));
    }
}

fn emoji_rule(state: &mut StateCore) {
    text_replace(state, false, |content, md, _env| emoji::apply(content, &md.discourse, &md.discourse.translations));
}

// ------------------------------------------------------------ onebox

fn is_top_level(href: &str) -> bool {
    static RE: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"(?i)https?://[^/]+[/?]").unwrap());
    let Some(m) = RE.find(href) else { return true };
    let end = RE.find_at(href, m.end()).map(|n| n.start()).unwrap_or(href.len());
    end == m.end()
}

fn onebox(state: &mut StateCore) {
    let host = &state.md.discourse.host;
    let max = state.md.discourse.max_oneboxes;
    let mut count = 0usize;
    for i in 1..state.tokens.len() {
        let (pt, pl) = (state.tokens[i - 1].is("paragraph_open"), state.tokens[i - 1].level);
        let mut inline_mode = !(pt && pl == 0);
        if !state.tokens[i].is("inline") {
            continue;
        }
        let leading = state.tokens[i].leading_space;
        let Some(children) = state.tokens[i].children.as_mut() else { continue };
        let n = children.len();
        let mut j = 0;
        while j + 2 < n {
            let c = &children[j];
            if !(c.is("link_open") && c.markup == "linkify" && c.info == "auto") {
                j += 1;
                continue;
            }
            let lead = if j == 0 { leading } else { children[j - 1].tag == "br" && children[j - 1].leading_space };
            if lead || (j > 0 && children[j - 1].tag != "br") {
                inline_mode = true;
            }
            if j + 3 < n && children[j + 3].tag != "br" {
                inline_mode = true;
            }
            let c = &children[j];
            if c.attrs.len() != 1 || c.attrs[0].0 != "href" {
                j += 1;
                continue;
            }
            let href = c.attrs[0].1.clone();
            let hb = href.as_bytes();
            let ok_href = (hb.len() >= 4 && hb[..4].eq_ignore_ascii_case(b"http")) || href.starts_with("//");
            if !ok_href || !children[j + 2].is("link_close") {
                j += 1;
                continue;
            }
            if inline_mode && is_top_level(&href) {
                j += 1;
                continue;
            }
            if count >= max {
                j += 1;
                continue;
            }
            count += 1;
            if !inline_mode {
                if let Some(html) = host.lookup_onebox(&href) {
                    for (k, t) in children[j..j + 3].iter_mut().enumerate() {
                        t.ttype = "html_raw".into();
                        t.content = if k == 0 { html.clone() } else { String::new() };
                    }
                } else {
                    let c = &mut children[j];
                    c.attrs.push(("class".into(), "onebox".into()));
                    c.attrs.push(("target".into(), "_blank".into()));
                }
            } else {
                match host.lookup_inline_onebox(&href) {
                    Some(found) if !found.title.is_empty() => {
                        children[j + 1].content = found.title;
                        children[j].attr_join("class", "inline-onebox");
                        if !found.css_class.is_empty() {
                            children[j].attr_join("class", &found.css_class);
                        }
                    }
                    Some(_) => {}
                    None => children[j].attr_join("class", "inline-onebox-loading"),
                }
            }
            j += 1;
        }
    }
}

// ------------------------------------------------------- typographer

fn replacements(state: &mut StateCore) {
    static RARE: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"\+-|\.\.\.|\?\?\?\?|!!!!|,,|--|-->|<--|->|<-|<->|<-->").unwrap());
    static SCOPED: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"(?i)\((tm|pa)\)").unwrap());
    for blk in (0..state.tokens.len()).rev() {
        let t = &mut state.tokens[blk];
        if !t.is("inline") {
            continue;
        }
        let scoped = SCOPED.is_match(&t.content);
        let rare = RARE.is_match(&t.content);
        let Some(children) = t.children.as_mut() else { continue };
        if scoped {
            for c in children.iter_mut().rev() {
                if c.is("text") && SCOPED.is_match(&c.content) {
                    c.content =
                        SCOPED.replace_all(&c.content, |caps: &regex::Captures| if caps[1].eq_ignore_ascii_case("tm") { "™" } else { "¶" }).into_owned();
                }
            }
        }
        if rare {
            let mut inside_autolink = 0;
            for c in children.iter_mut().rev() {
                if c.is("text") && inside_autolink == 0 && RARE.is_match(&c.content) {
                    c.content = replace_rare(&c.content);
                }
                if c.is("link_open") && c.info == "auto" {
                    inside_autolink -= 1;
                }
                if c.is("link_close") && c.info == "auto" {
                    inside_autolink += 1;
                }
            }
        }
    }
}

fn replace_rare(s: &str) -> String {
    use fancy_regex::Regex as F;
    static RES: LazyLock<Vec<(F, &'static str)>> = LazyLock::new(|| {
        let ws = r"[\s\x{feff}]";
        vec![
            (F::new(r"\+-").unwrap(), "±"),
            (F::new(&format!(r"(?m)(^|{ws})-{{1,2}}>({ws}|$)")).unwrap(), " → "),
            (F::new(&format!(r"(?m)(^|{ws})<-{{1,2}}({ws}|$)")).unwrap(), " ← "),
            (F::new(&format!(r"(?m)(^|{ws})<-{{1,2}}>({ws}|$)")).unwrap(), " ↔ "),
            (F::new(r"\.{3,}").unwrap(), "…"),
            (F::new(r"([?!])…").unwrap(), "$1.."),
            (F::new(r"([?!]){4,}").unwrap(), "$1$1$1"),
            (F::new(r",{2,}").unwrap(), ","),
            (F::new(r"(?m)(^|[^-])---(?=[^-]|$)").unwrap(), "$1\u{2014}"),
            (F::new(&format!(r"(?m)(^|{ws})--(?={ws}|$)")).unwrap(), "$1\u{2013}"),
            (F::new(r"(?m)(^|[^-\s\x{feff}])--(?=[^-\s\x{feff}]|$)").unwrap(), "$1\u{2013}"),
        ]
    });
    let mut out = s.to_string();
    for (re, rep) in RES.iter() {
        if let Ok(true) = re.is_match(&out) {
            out = replace_all(re, &out, rep);
        }
    }
    out
}

// ------------------------------------------------------------ anchor

fn anchor(state: &mut StateCore) {
    let cfg = &state.md.discourse;
    let mut lvl = 0i32;
    let mut heading_id = 0;
    let label = cfg.host.t("post.heading_anchor");
    for idx in 0..state.tokens.len() {
        let t = &state.tokens[idx];
        if t.is("blockquote_open") || (t.is("bbcode_open") && t.tag == "aside") {
            lvl += 1;
        } else if t.is("blockquote_close") || (t.is("bbcode_close") && t.tag == "aside") {
            lvl -= 1;
        }
        if lvl > 0 || !state.tokens[idx].is("heading_open") {
            continue;
        }
        let mut slug = String::new();
        let lower = state.tokens[idx + 1].content.to_lowercase();
        let mut in_ws = false;
        for c in lower.chars() {
            if is_js_space(c) {
                if !in_ws {
                    slug.push('-');
                }
                in_ws = true;
                continue;
            }
            in_ws = false;
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                slug.push(c);
            }
        }
        let mut collapsed = String::with_capacity(slug.len());
        for c in slug.chars() {
            if c == '-' && collapsed.ends_with('-') {
                continue;
            }
            collapsed.push(c);
        }
        let mut slug = collapsed.trim_matches('-').to_string();
        if slug.bytes().next().map(|b| !b.is_ascii_lowercase()).unwrap_or(false) {
            slug = format!("h-{slug}");
        }
        heading_id += 1;
        let mut slug = format!("{}-{heading_id}", if slug.is_empty() { "h" } else { &slug });
        if let Some(pid) = cfg.post_id {
            slug = format!("p-{pid}-{slug}");
        }
        let mut open = Token::new("link_open", "a", 1);
        open.attr_set("name", slug.clone());
        open.attr_set("class", "anchor");
        open.attr_set("href", format!("#{slug}"));
        open.attr_set("aria-label", label.clone());
        let close = Token::new("link_close", "a", -1);
        let ch = state.tokens[idx + 1].children.get_or_insert_with(Vec::new);
        ch.insert(0, close);
        ch.insert(0, open);
    }
}

// ------------------------------------------------------------ uploads

const EMPHASIS_CHARS: &[u8] = b"_*~";

fn reconstruct_literal(tokens: &[Token]) -> String {
    let mut r = String::new();
    for t in tokens {
        if t.is("text") || t.is("text_special") {
            r.push_str(&t.content);
        } else if t.is("code_inline") {
            let m = if t.markup.is_empty() { "`" } else { t.markup.as_str() };
            r.push_str(m);
            r.push_str(&t.content);
            r.push_str(m);
        } else if t.ttype.ends_with("_open") || t.ttype.ends_with("_close") {
            if !t.markup.is_empty() && t.markup.bytes().all(|b| EMPHASIS_CHARS.contains(&b)) {
                r.push_str(&t.markup);
            }
        } else if t.is("softbreak") || t.is("hardbreak") {
            r.push(' ');
        } else if let Some(c) = &t.children {
            r.push_str(&reconstruct_literal(c));
        }
    }
    r
}

fn literalize_upload_labels(state: &mut StateCore) {
    for block in state.tokens.iter_mut() {
        let Some(children) = block.children.as_mut() else { continue };
        let mut i = 0;
        while i < children.len() {
            if children[i].is("image") {
                if children[i].attr_get("src").map(|s| s.starts_with("upload://")).unwrap_or(false) {
                    let lit = reconstruct_literal(children[i].children.as_deref().unwrap_or(&[]));
                    children[i].children = Some(vec![Token::text(lit.clone())]);
                    children[i].content = lit;
                }
            } else if children[i].is("link_open") && children[i].attr_get("href").map(|s| s.starts_with("upload://")).unwrap_or(false) {
                let mut j = i + 1;
                while j < children.len() && !children[j].is("link_close") {
                    j += 1;
                }
                if j > i + 1 {
                    let lit = reconstruct_literal(&children[i + 1..j]);
                    children.splice(i + 1..j, [Token::text(lit)]);
                }
            }
            i += 1;
        }
    }
}

fn locator(url: &str) -> String {
    format!("___REPLACE_UPLOAD_SRC_{url}___")
}

/// `findUploadsInHtml`: runs the html through xss and swaps upload srcs for locators.
fn find_uploads_in_html(content: &str, found: &mut Vec<String>) -> Option<String> {
    use super::sanitize::{attr, get_attrs, parse_attr, parse_tag};
    if !content.contains("upload://") {
        return None;
    }
    let mut any = false;
    let out = parse_tag(content, |_, tag, html, closing, out| {
        if closing {
            out.push_str("</");
            out.push_str(tag);
            out.push('>');
            return;
        }
        let (ah, self_closing) = get_attrs(html);
        let attrs = parse_attr(ah, |name, value| {
            if tag == "img" && name == "src" && value.starts_with("upload://") {
                found.push(value.to_string());
                any = true;
                return Some(locator(value));
            }
            Some(attr(name, value))
        });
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
    });
    any.then_some(out)
}

enum UploadRef {
    Html(usize, Option<usize>),
    Attr(usize, Option<usize>, usize),
}

fn tok_at(tokens: &mut [Token], bi: usize, ci: Option<usize>) -> &mut Token {
    match ci {
        None => &mut tokens[bi],
        Some(c) => &mut tokens[bi].children.as_mut().unwrap()[c],
    }
}

fn upload_protocol(state: &mut StateCore) {
    let cfg = &state.md.discourse;
    let mut uploads: Vec<(UploadRef, String)> = Vec::new();
    for (bi, block) in state.tokens.iter_mut().enumerate() {
        let visit = |t: &mut Token, ci: Option<usize>, uploads: &mut Vec<(UploadRef, String)>| {
            if t.tag == "img" || t.tag == "a" {
                if let Some(k) = t.attrs.iter().position(|(_, v)| v.starts_with("upload://")) {
                    uploads.push((UploadRef::Attr(bi, ci, k), t.attrs[k].1.clone()));
                }
            } else if t.is("html_block") || t.is("html_inline") {
                let mut found = Vec::new();
                if let Some(nc) = find_uploads_in_html(&t.content, &mut found) {
                    t.content = nc;
                }
                for f in found {
                    uploads.push((UploadRef::Html(bi, ci), f));
                }
            }
        };
        visit(block, None, &mut uploads);
        if let Some(ch) = block.children.as_mut() {
            for (ci, c) in ch.iter_mut().enumerate() {
                visit(c, Some(ci), &mut uploads);
                // Image children never hold uploads, so one level is enough.
            }
        }
    }
    if uploads.is_empty() {
        return;
    }
    let mut seen = std::collections::HashSet::new();
    let srcs: Vec<String> = uploads.iter().filter(|u| seen.insert(&u.1)).map(|u| u.1.clone()).collect();
    let long = cfg.host.lookup_upload_urls(&srcs);
    let paths = &cfg.paths;
    for (r, orig) in uploads {
        let mapped = long.get(&orig);
        match r {
            UploadRef::Html(bi, ci) => {
                let t = tok_at(&mut state.tokens, bi, ci);
                let attrs = match mapped {
                    Some((url, _, sha)) => format!("{} {}", super::sanitize::attr("src", url), super::sanitize::attr("data-base62-sha1", sha)),
                    None => {
                        format!("{} {}", super::sanitize::attr("src", &paths.get_url("/images/transparent.png")), super::sanitize::attr("data-orig-src", &orig))
                    }
                };
                t.content = t.content.replacen(&locator(&orig), &attrs, 1);
            }
            UploadRef::Attr(bi, ci, k) => {
                let t = tok_at(&mut state.tokens, bi, ci);
                if t.tag == "img" {
                    match mapped {
                        Some((url, _, sha)) => {
                            t.attrs[k].1 = url.clone();
                            t.attrs.push(("data-base62-sha1".into(), sha.clone()));
                        }
                        None => {
                            let media = t.content.contains("|video") || t.content.contains("|audio");
                            t.attrs[k].1 = paths.get_url(if media { "/404" } else { "/images/transparent.png" });
                            t.attrs.push(("data-orig-src".into(), orig.clone()));
                        }
                    }
                } else {
                    match mapped {
                        Some((url, short, _)) => {
                            let secure = cfg.secure_uploads && (url.contains("secure-media-uploads") || url.contains("secure-uploads"));
                            t.attrs[k].1 = if secure { url.clone() } else { short.clone() };
                        }
                        None => {
                            t.attrs[k].1 = paths.get_url("/404");
                            t.attrs.push(("data-orig-href".into(), orig.clone()));
                        }
                    }
                }
            }
        }
    }
}

// ------------------------------------------------------------ image controls

const IMAGE_SCALES: [&str; 3] = ["100", "75", "50"];

fn digit_run(b: &[u8]) -> usize {
    b.iter().take_while(|c| c.is_ascii_digit()).count()
}

/// `/^\d{1,4}x\d{1,4}(,\s*\d{1,3}%)?$/`
fn is_image_size(part: &str) -> bool {
    let b = part.as_bytes();
    let w = digit_run(b);
    if !(1..=4).contains(&w) || b.get(w) != Some(&b'x') {
        return false;
    }
    let h = digit_run(&b[w + 1..]);
    if !(1..=4).contains(&h) {
        return false;
    }
    let rest = &part[w + 1 + h..];
    if rest.is_empty() {
        return true;
    }
    let Some(rest) = rest.strip_prefix(',') else { return false };
    let rest = rest.trim_start_matches(is_js_space);
    let p = digit_run(rest.as_bytes());
    (1..=3).contains(&p) && &rest[p..] == "%"
}

/// `/\d{1,4}x\d{1,4}/`, unanchored.
fn has_image_size(part: &str) -> bool {
    part.as_bytes().windows(3).any(|w| w[0].is_ascii_digit() && w[1] == b'x' && w[2].is_ascii_digit())
}

fn append_image_metadata(index: usize, t: &mut Token) {
    let scale = t
        .content
        .split('|')
        .find(|p| has_image_size(p))
        .map(|p| js_trim(p.rsplit(',').next().unwrap_or("")).replacen('%', "", 1))
        .filter(|s| IMAGE_SCALES.contains(&s.as_str()))
        .unwrap_or_else(|| "100".into());
    t.attrs.push(("data-image-index".into(), index.to_string()));
    t.attrs.push(("data-scale".into(), scale));
}

fn append_image_run(tokens: &mut [Token]) {
    let count = tokens.iter().filter(|t| t.is("image")).count();
    if let Some(first) = tokens.first_mut() {
        if first.tag == "img" && first.attr_index("data-image-index").is_some() {
            first.attrs.push(("data-image-run".into(), count.to_string()));
        }
    }
}

/// `image-controls.js`: marks upload images with their index and scale for the composer preview.
fn image_controls(state: &mut StateCore) {
    let mut index = 0;
    for block in state.tokens.iter_mut() {
        // Children are checked against the block's content, as in the JavaScript.
        let upload = block.content.contains("upload://");
        if block.tag == "img" && upload && block.content.split('|').any(is_image_size) {
            append_image_metadata(index, block);
            index += 1;
        }
        let Some(children) = block.children.as_mut() else { continue };
        for c in children.iter_mut() {
            if c.tag == "img" && upload && c.content.split('|').any(is_image_size) {
                append_image_metadata(index, c);
                index += 1;
            }
        }
        append_image_run(children);
    }
    append_image_run(&mut state.tokens);
}

// ------------------------------------------------------------ tables

const PIPE_PLACEHOLDER: char = '\0';

fn link_end_with_pipe(st: &mut StateInline, start: usize, is_image: bool) -> Option<usize> {
    let inline_end = st.pos;
    let label_marker = start + if is_image { 1 } else { 0 };
    let label_end = inline::parse_link_label(st, label_marker, !is_image);
    if label_end < 0 {
        return None;
    }
    let dm = label_end as usize + 1;
    let b = st.src.as_bytes();
    let mut end = None;
    if b.get(dm) == Some(&b'(') && inline_end > dm + 1 {
        end = Some(inline_end);
    } else if b.get(dm) == Some(&b'[') {
        let re = inline::parse_link_label(st, dm, false);
        if re >= 0 {
            end = Some(re as usize + 1);
        }
    }
    let end = end.filter(|&e| e > 0)?;
    st.src[start..end].contains('|').then_some(end)
}

fn protect_line_pipes(md: &MarkdownIt, env: &mut Env, line: &str) -> Option<String> {
    if !line.contains('|') || !line.contains('[') {
        return None;
    }
    let mut toks = Vec::new();
    let mut st = StateInline::new(line, md, env, &mut toks);
    let mut output = String::new();
    let mut copied = 0;
    while st.pos < line.len() {
        let start = st.pos;
        let is_image = line[start..].starts_with("![");
        inline::skip_token(&mut st);
        if !is_image && line.as_bytes()[start] != b'[' {
            continue;
        }
        if let Some(end) = link_end_with_pipe(&mut st, start, is_image) {
            output.push_str(&line[copied..start]);
            output.push_str(&line[start..end].replace('|', "\0"));
            copied = end;
            st.pos = end;
        }
    }
    if copied > 0 {
        output.push_str(&line[copied..]);
        Some(output)
    } else {
        None
    }
}

fn protect_link_pipes(state: &mut StateCore) {
    if !state.src.contains('|') || !state.src.contains('[') {
        return;
    }
    let md = state.md;
    let mut out = String::with_capacity(state.src.len());
    let mut changed = false;
    for (i, line) in state.src.split('\n').enumerate() {
        if i > 0 {
            out.push('\n');
        }
        match protect_line_pipes(md, state.env, line) {
            Some(l) => {
                changed = true;
                out.push_str(&l);
            }
            None => out.push_str(line),
        }
    }
    if changed {
        state.src = out;
    }
}

fn restore_link_pipes(state: &mut StateCore) {
    if !state.src.contains(PIPE_PLACEHOLDER) {
        return;
    }
    for t in state.tokens.iter_mut() {
        if t.content.contains(PIPE_PLACEHOLDER) {
            t.content = t.content.replace(PIPE_PLACEHOLDER, "|");
        }
        if t.info.contains(PIPE_PLACEHOLDER) {
            t.info = t.info.replace(PIPE_PLACEHOLDER, "|");
        }
    }
    state.src = state.src.replace(PIPE_PLACEHOLDER, "|");
}

// ------------------------------------------------------------ block rules

fn ai_blockquote(state: &mut StateBlock, line: usize, _end: usize, silent: bool) -> bool {
    if silent {
        return false;
    }
    let ok = match state.tokens.last() {
        Some(q) => q.is("blockquote_open") && q.map.map(|m| m[0]) == Some(line),
        None => false,
    };
    if !ok || state.s_count[line] - state.blk_indent >= 4 {
        return false;
    }
    let start = state.b_marks[line] + state.t_shift[line];
    let text = js_trim_end(&state.src[start..state.e_marks[line]]);
    if text != "[!AI]" {
        return false;
    }
    state.tokens.last_mut().unwrap().attr_set("data-ai-generated", "true");
    state.line = line + 1;
    true
}

fn paragraph(state: &mut StateBlock, start_line: usize, _end_line: usize, _silent: bool) -> bool {
    let end_line = state.line_max;
    let old_parent = state.parent_type;
    state.parent_type = "paragraph";
    let mut next_line = start_line + 1;
    while next_line < end_line && !state.is_empty(next_line) {
        if state.s_count[next_line] - state.blk_indent > 3 || state.s_count[next_line] < 0 {
            next_line += 1;
            continue;
        }
        if state.terminates("paragraph", next_line, end_line) {
            break;
        }
        next_line += 1;
    }
    let content = state.get_lines(start_line, next_line, state.blk_indent, false);
    let mut leading = false;
    for c in content.encode_utf16() {
        if c == 0x0a {
            leading = false;
        } else if is_white_space(c as u32) {
            leading = true;
        } else {
            break;
        }
    }
    let content = js_trim(&content).to_string();
    state.line = next_line;
    let t = state.push("paragraph_open", "p", 1);
    t.map = Some([start_line, next_line]);
    t.leading_space = leading;
    let t = state.push("inline", "", 0);
    t.content = content;
    t.map = Some([start_line, next_line]);
    t.children = Some(Vec::new());
    t.leading_space = leading;
    state.push("paragraph_close", "p", -1);
    state.parent_type = old_parent;
    true
}

fn img_line(text: &str) -> bool {
    let b = text.as_bytes();
    if b.len() < 4 || !b[..4].eq_ignore_ascii_case(b"<img") {
        return false;
    }
    let t = js_trim_end(text);
    t.ends_with('>') && !t.contains(['\n', '\r', '\u{2028}', '\u{2029}'])
}

fn html_img(state: &mut StateBlock, start_line: usize, end_line: usize, _silent: bool) -> bool {
    let pos = state.b_marks[start_line] + state.t_shift[start_line];
    let max = state.e_marks[start_line];
    if state.s_count[start_line] - state.blk_indent >= 4 || !state.md.options.html {
        return false;
    }
    if state.byte(pos) != b'<' || !matches!(state.byte(pos + 1), b'I' | b'i') {
        return false;
    }
    let first = &state.src[pos..max];
    if !img_line(first) {
        return false;
    }
    let mut lines = vec![first.to_string()];
    let mut next_line = start_line + 1;
    while next_line < end_line {
        let p = state.b_marks[next_line] + state.t_shift[next_line];
        let m = state.e_marks[next_line];
        let lt = &state.src[p..m];
        if js_trim(lt).is_empty() || !img_line(lt) {
            break;
        }
        lines.push(lt.to_string());
        next_line += 1;
    }
    state.line = next_line;
    let old_parent = state.parent_type;
    state.parent_type = "paragraph";
    state.push("paragraph_open", "p", 1).map = Some([start_line, next_line]);
    let t = state.push("inline", "", 0);
    t.content = lines.join("\n");
    t.map = Some([start_line, next_line]);
    t.children = Some(Vec::new());
    state.push("paragraph_close", "p", -1);
    state.parent_type = old_parent;
    true
}

// ------------------------------------------------------------ quotes

pub fn quote_before(state: &mut StateBlock, info: &BBTag) {
    let cfg = &state.md.discourse;
    let mut username: Option<String> = None;
    let mut post_number: Option<i64> = None;
    let mut topic_id: Option<i64> = None;
    let mut full = false;
    let mut display_name: Option<String> = None;
    if let Some(q) = info.attr("_default").filter(|q| !q.is_empty()) {
        let split = split_comma_ws(q);
        username = Some(split[0].clone());
        let mut post_number_text = String::from("undefined");
        let mut display_name_end = None;
        for i in 1..split.len() {
            let s = &split[i];
            if let Some(r) = s.strip_prefix("post:") {
                post_number = parse_int(r);
                post_number_text = post_number.map_or("NaN".into(), |n| n.to_string());
                continue;
            }
            if let Some(r) = s.strip_prefix("topic:") {
                topic_id = parse_int(r);
                continue;
            }
            if has_full_true(s) {
                full = true;
                continue;
            }
            if let Some(r) = s.strip_prefix("username:") {
                display_name_end = Some(format!("post:{post_number_text}"));
                username = Some(r.to_string());
                continue;
            }
        }
        if let Some(end) = display_name_end {
            // JavaScript's `slice(0, -1)` when the post isn't there.
            let end = split.iter().position(|x| *x == end).unwrap_or(split.len() - 1);
            display_name = Some(split[..end].join(", "));
        }
    }
    let (avatar, group) = match cfg.host.quoted_post(post_number, topic_id) {
        Some(post) => (post.avatar_html, Some(post.group)),
        None => (avatar_img(username.as_deref(), cfg), username.as_deref().and_then(|u| cfg.host.lookup_primary_user_group(u))),
    };
    let display = display_name.filter(|d| !d.is_empty()).or_else(|| username.as_ref().map(|u| cfg.host.format_username(u)));

    let mut attrs: Vec<(crate::mdit::token::Str, String)> = Vec::new();
    match group.filter(|g| !g.is_empty()) {
        Some(g) => attrs.push(("class".into(), format!("quote group-{g}"))),
        None => attrs.push(("class".into(), "quote no-group".into())),
    }
    let has_user = username.as_deref().map(|u| !u.is_empty()).unwrap_or(false);
    if has_user {
        attrs.push(("data-username".into(), username.clone().unwrap()));
    }
    if let Some(d) = display.as_ref().filter(|d| !d.is_empty() && Some(*d) != username.as_ref()) {
        attrs.push(("data-display-name".into(), d.clone()));
    }
    if let Some(p) = post_number.filter(|p| *p != 0) {
        attrs.push(("data-post".into(), p.to_string()));
    }
    if let Some(t) = topic_id.filter(|t| *t != 0) {
        attrs.push(("data-topic".into(), t.to_string()));
    }
    if full {
        attrs.push(("data-full".into(), "true".into()));
    }
    state.push("bbcode_open", "aside", 1).attrs = attrs;
    if has_user {
        let for_other = cfg.topic_id.map(|t| Some(t) != topic_id).unwrap_or(false);
        let off_topic = post_number.filter(|p| *p != 0).is_some() && cfg.topic_info && (for_other || cfg.force_quote_link);
        state.push("quote_header_open", "div", 1).attrs = vec![("class".into(), "title".into())];
        state.push("quote_controls_open", "div", 1).attrs = vec![("class".into(), "quote-controls".into())];
        state.push("quote_controls_close", "div", -1);
        if !avatar.is_empty() {
            state.push("html_inline", "", 0).content = avatar;
        }
        if off_topic {
            if let Some((href, title)) = topic_id.and_then(|t| cfg.host.get_topic_info(t)) {
                let mut href = href;
                if let Some(p) = post_number.filter(|p| *p > 0) {
                    href = format!("{href}/{p}");
                }
                let t = state.push("link_open", "a", 1);
                t.attrs = vec![("href".into(), href)];
                t.block = false;
                let title = if cfg.enable_emoji { emoji::unescape(&title, cfg) } else { title };
                state.push("html_inline", "", 0).content = title;
                state.push("link_close", "a", -1).block = false;
            }
        } else {
            state.push("text", "", 0).content = format!(" {}:", display.clone().unwrap_or_default());
        }
        state.push("quote_header_close", "div", -1);
    }
    let t = state.push("bbcode_open", "blockquote", 1);
    if info.attr("ai") == Some("") {
        t.attrs = vec![("data-ai-generated".into(), "true".into())];
        let badge = super::render::ai_badge(state.md);
        state.push("html_inline", "", 0).content = badge;
    }
}

fn split_comma_ws(s: &str) -> Vec<String> {
    // `split(/\,\s*/)`
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == ',' {
            out.push(std::mem::take(&mut cur));
            while chars.peek().map(|c| is_js_space(*c)).unwrap_or(false) {
                chars.next();
            }
        } else {
            cur.push(c);
        }
    }
    out.push(cur);
    out
}

fn has_full_true(s: &str) -> bool {
    let mut i = 0;
    while let Some(p) = s[i..].find("full:") {
        let rest = s[i + p + 5..].trim_start_matches(is_js_space);
        if rest.starts_with("true") {
            return true;
        }
        i += p + 1;
    }
    false
}

/// `parseInt(s, 10)`; `None` stands for NaN.
fn parse_int(s: &str) -> Option<i64> {
    let t = js_trim(s);
    let (neg, digits) = match t.as_bytes().first() {
        Some(b'-') => (true, &t[1..]),
        Some(b'+') => (false, &t[1..]),
        _ => (false, t),
    };
    let n: String = digits.chars().take_while(|c| c.is_ascii_digit()).collect();
    if n.is_empty() {
        return None;
    }
    let v: i64 = n.parse().ok()?;
    Some(if neg { -v } else { v })
}

fn avatar_img(username: Option<&str>, cfg: &EngineConfig) -> String {
    let template = cfg.host.avatar_template(username.unwrap_or("undefined"));
    if template.is_empty() {
        return String::new();
    }
    let size = 24;
    let raw = cfg.avatar_sizes.iter().copied().find(|s| *s >= size * 2).or_else(|| cfg.avatar_sizes.last().copied()).unwrap_or(size * 2);
    let url = cfg.paths.get_url(&template.replace("{size}", &raw.to_string()));
    format!("<img alt='' width='{size}' height='{size}' src='{url}' class='avatar'>")
}
