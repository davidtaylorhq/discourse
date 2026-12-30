//! Renderer overrides from engine.js and features/code.js, plus unhoisting.

use crate::mdit::renderer::{render_inline_as_text, render_token};
use crate::mdit::token::Token;
use crate::mdit::utils::*;
use crate::mdit::{Env, MarkdownIt};
use std::sync::LazyLock;

pub fn ai_badge(md: &MarkdownIt) -> String {
    let h = &md.discourse.host;
    format!(
        "<span class=\"ai-badge\" data-ai-label=\"{}\" title=\"{}\"></span>",
        escape_html(&h.t("post.ai_generated")),
        escape_html(&h.t("post.ai_generated_title"))
    )
}

struct CodeInfo {
    tag: String,
    attrs: Vec<(String, String)>,
}

fn strip_first_non_ascii(s: &str) -> std::borrow::Cow<'_, str> {
    match s.char_indices().find(|(_, c)| !c.is_ascii()) {
        Some((i, c)) => format!("{}{}", &s[..i], &s[i + c.len_utf8()..]).into(),
        None => s.into(),
    }
}

fn extract_token_info(info: &str) -> Option<CodeInfo> {
    if info.is_empty() {
        return None;
    }
    let trimmed = js_trim(info);
    let lang_end = trimmed.char_indices().find(|(_, c)| is_js_space(*c)).map(|(i, _)| i).unwrap_or(trimmed.len());
    let mut language = &trimmed[..lang_end];
    let rest = trimmed[lang_end..].trim_start_matches(is_js_space);
    let mut options = match rest.find(['\n', '\r', '\u{2028}', '\u{2029}']) {
        Some(i) => &rest[..i],
        None => rest,
    };
    // `/^\s+ai(?:[\s,]|$)/`
    let lead = info.trim_start_matches(is_js_space);
    if lead.len() < info.len() && lead.starts_with("ai") {
        let after = lead[2..].chars().next();
        if after.map(|c| is_js_space(c) || c == ',').unwrap_or(true) {
            language = "";
            options = trimmed;
        }
    }
    if !language.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'+' || b == b'-') {
        return None;
    }
    let tag = unescape_all(&strip_first_non_ascii(language));
    let mut attrs: Vec<(String, String)> = Vec::new();
    if !options.is_empty() {
        for pair in unescape_all(&strip_first_non_ascii(options)).split(',') {
            let t = js_trim(pair);
            let option = t.split(is_js_space).next().unwrap_or("");
            let mut kv = option.split('=');
            let key = kv.next().unwrap_or("");
            let value = kv.next().unwrap_or("");
            if option == "ai" {
                set(&mut attrs, "ai", "true".into());
            } else if !key.is_empty() && key != "ai" && !value.is_empty() {
                set(&mut attrs, key, value.into());
            }
        }
    }
    Some(CodeInfo { tag, attrs })
}

fn set(attrs: &mut Vec<(String, String)>, k: &str, v: String) {
    if let Some(e) = attrs.iter_mut().find(|(n, _)| n == k) {
        e.1 = v;
    } else {
        attrs.push((k.to_string(), v));
    }
}

pub fn fence(out: &mut String, token: &Token, md: &MarkdownIt) {
    let info = extract_token_info(&token.info);
    let tag = info.as_ref().map(|i| i.tag.clone()).filter(|t| !t.is_empty()).unwrap_or_else(|| md.discourse.default_code_lang.clone());
    let mut attrs = info.map(|i| i.attrs).unwrap_or_default();
    let class = if matches!(tag.as_str(), "text" | "pre" | "plain") {
        "lang-plaintext".to_string()
    } else if tag == "auto" {
        "lang-auto".to_string()
    } else {
        set(&mut attrs, "wrap", tag.clone());
        format!("lang-{}", escape_html(&tag))
    };
    out.push_str("<pre");
    for (k, v) in attrs.iter() {
        out.push(' ');
        out.push_str("data-code-");
        escape_html_into(out, k);
        out.push_str("=\"");
        escape_html_into(out, v);
        out.push('"');
    }
    out.push('>');
    if attrs.iter().any(|(k, v)| k == "ai" && v == "true") {
        out.push_str(&ai_badge(md));
    }
    out.push_str("<code class=\"");
    out.push_str(&class);
    out.push_str("\">");
    escape_html_into(out, &token.content);
    out.push_str("</code></pre>\n");
}

static IMG_SIZE: LazyLock<regex::Regex> =
    LazyLock::new(|| regex::Regex::new(r"^([1-9][0-9]*)x([1-9][0-9]*)([\s\x{feff}]*,[\s\x{feff}]*(x?)([1-9][0-9]{0,2})([%x]?))?$").unwrap());

pub fn extract_data_attribute(s: &str) -> Option<(String, String)> {
    let sep = s.find('=')?;
    let key = format!("data-{}", &s[..sep]).to_lowercase();
    let ok = key[5..].chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | ':' | '.'));
    if !ok {
        return None;
    }
    Some((key, s[sep + 1..].to_string()))
}

fn known_suffix(seg: &str) -> bool {
    matches!(seg, "video" | "audio" | "thumbnail") || IMG_SIZE.is_match(seg) || extract_data_attribute(seg).is_some()
}

fn js_num(v: f64) -> String {
    // parseInt(number) of a finite value in plain notation truncates.
    format!("{}", v.trunc() as i64)
}

pub fn image(out: &mut String, tokens: &mut [Token], idx: usize, md: &MarkdownIt, _env: &mut Env) {
    let mut alt = String::new();
    if let Some(c) = &tokens[idx].children {
        render_inline_as_text(&mut alt, c);
    }
    let split: Vec<&str> = alt.split('|').collect();
    let mut suffix_start = split.len();
    while suffix_start > 1 && known_suffix(split[suffix_start - 1]) {
        suffix_start -= 1;
    }
    let alt_text = split[..suffix_start].join("|");
    let suffixes = &split[suffix_start..];
    let token = &mut tokens[idx];
    if let Some(&t) = suffixes.first() {
        if t == "video" || t == "audio" {
            if t == "video" && md.discourse.previewing {
                let orig = token.attr_get("data-orig-src").filter(|o| !o.is_empty()).or(token.attr_get("src")).unwrap_or("null");
                let name = &orig[orig.rfind('/').map_or(0, |i| i + 1)..];
                let id = escape_html(name.split('.').next().unwrap_or(""));
                out.push_str(&format!(
                    "<div class=\"onebox-placeholder-container\" data-orig-src-id=\"{id}\">\n        <span class=\"placeholder-icon video\"></span>\n      </div>"
                ));
                return;
            }
            let src = escape_html(token.attr_get("src").unwrap_or("null"));
            let orig = token.attr_get("data-orig-src").map(|o| format!("data-orig-src=\"{}\"", escape_html(o))).unwrap_or_default();
            if t == "video" {
                out.push_str(&format!("<div class=\"video-placeholder-container\" data-video-src=\"{src}\" {orig}>\n  </div>"));
            } else {
                out.push_str(&format!("<audio preload=\"metadata\" controls>\n    <source src=\"{src}\" {orig}>\n    <a href=\"{src}\">{src}</a>\n  </audio>"));
            }
            return;
        }
    }
    for s in suffixes {
        if let Some(m) = IMG_SIZE.captures(s) {
            let mut width = m[1].to_string();
            let mut height = m[2].to_string();
            let m4 = m.get(4).map(|x| x.as_str()).unwrap_or("");
            let m5 = m.get(5).map(|x| x.as_str()).unwrap_or("");
            let m6 = m.get(6).map(|x| x.as_str()).unwrap_or("");
            let w: f64 = width.parse().unwrap_or(f64::NAN);
            let h: f64 = height.parse().unwrap_or(f64::NAN);
            if !m5.is_empty() && m6 == "%" {
                let p = m5.parse::<f64>().unwrap() / 100.0;
                width = js_num(w * p);
                height = js_num(h * p);
            }
            if !m5.is_empty() && m6 == "x" {
                let wr = m5.parse::<f64>().unwrap() / w;
                width = m5.to_string();
                height = js_num(h * wr);
            }
            if !m5.is_empty() && m4 == "x" && m6.is_empty() {
                let hr = m5.parse::<f64>().unwrap() / h;
                height = m5.to_string();
                width = js_num(w * hr);
            }
            if token.attr_index("width").is_none() {
                token.attrs.push(("width".into(), width));
            }
            if token.attr_index("height").is_none() {
                token.attrs.push(("height".into(), height));
            }
            if md.discourse.previewing && m6 != "x" && m4 != "x" {
                token.attrs.push(("class".into(), "resizable".into()));
            }
        } else if let Some((k, v)) = extract_data_attribute(s) {
            token.attrs.push((k.into(), v));
        } else if *s == "thumbnail" {
            token.attrs.push(("data-thumbnail".into(), "true".into()));
        }
    }
    if alt_text.is_empty() {
        token.attr_set("role", "presentation");
    } else {
        token.attr_set("alt", alt_text);
    }
    render_token(out, tokens, idx, md);
}

pub fn link_open(out: &mut String, tokens: &mut [Token], idx: usize, md: &MarkdownIt) {
    let mut last_text = None;
    for i in idx + 1..tokens.len() {
        if tokens[i].is("link_close") {
            break;
        }
        if tokens[i].is("text") && !tokens[i].content.is_empty() {
            last_text = Some(i);
        }
    }
    if let Some(li) = last_text {
        if tokens[li].content.contains('|') || tokens[li].content == "attachment" || tokens[li].content.contains('=') {
            let content = std::mem::take(&mut tokens[li].content);
            let mut kept: Vec<&str> = Vec::new();
            for part in content.split('|') {
                if part == "attachment" {
                    tokens[idx].attrs.insert(0, ("class".into(), part.to_string()));
                } else if let Some((k, v)) = extract_data_attribute(part) {
                    tokens[idx].attrs.push((k.into(), v));
                } else {
                    kept.push(part);
                }
            }
            tokens[li].content = if kept.is_empty() { content.clone() } else { kept.join("|") };
        }
    }
    render_token(out, tokens, idx, md);
}

pub fn html_raw(out: &mut String, token: &Token, env: &mut Env) {
    if token.content.is_empty() {
        return;
    }
    let id = env.discourse.guid();
    env.discourse.hoisted.push((id.clone(), token.content.clone()));
    out.push_str(&id);
}

pub fn unhoist(hoisted: &[(String, String)], cooked: &str) -> String {
    if hoisted.is_empty() {
        return cooked.to_string();
    }
    fn restore(h: &[(String, String)], s: &str, out: &mut String) {
        let b = s.as_bytes();
        let mut i = 0;
        let mut last = 0;
        while i < b.len() {
            if !s.is_char_boundary(i) {
                i += 1;
                continue;
            }
            if b[i] == b'<' {
                if let Some(e) = s[i..].find('>') {
                    out.push_str(&s[last..i]);
                    let mut tag = s[i..i + e + 1].to_string();
                    for (k, _) in h {
                        if tag.contains(k.as_str()) {
                            tag = tag.replace(k.as_str(), "");
                        }
                    }
                    out.push_str(&tag);
                    i += e + 1;
                    last = i;
                    continue;
                }
            }
            if let Some((k, v)) = h.iter().find(|(k, _)| s[i..].starts_with(k.as_str())) {
                out.push_str(&s[last..i]);
                restore(h, v, out);
                i += k.len();
                last = i;
                continue;
            }
            i += 1;
        }
        out.push_str(&s[last..]);
    }
    let mut out = String::with_capacity(cooked.len());
    restore(hoisted, cooked, &mut out);
    out
}
