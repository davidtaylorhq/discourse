use super::token::Token;
use super::utils::*;
use super::{Env, MarkdownIt};
use crate::discourse::render as dr;

pub fn render_attrs(out: &mut String, t: &Token) {
    for (n, v) in &t.attrs {
        out.push(' ');
        escape_html_into(out, n);
        out.push_str("=\"");
        escape_html_into(out, v);
        out.push('"');
    }
}

pub fn render_token(out: &mut String, tokens: &[Token], idx: usize, md: &MarkdownIt) {
    let t = &tokens[idx];
    if t.hidden {
        return;
    }
    let mut prev = idx as isize - 1;
    while prev >= 0 && tokens[prev as usize].hidden && tokens[prev as usize].nesting == 0 {
        prev -= 1;
    }
    if t.block && t.nesting != -1 && prev >= 0 && tokens[prev as usize].hidden && tokens[prev as usize].nesting == -1 {
        out.push('\n');
    }
    out.push_str(if t.nesting == -1 { "</" } else { "<" });
    out.push_str(&t.tag);
    render_attrs(out, t);
    if t.nesting == 0 && md.options.xhtml_out {
        out.push_str(" /");
    }
    let mut need_lf = false;
    if t.block {
        need_lf = true;
        if t.nesting == 1 {
            let mut next = idx + 1;
            while next < tokens.len() && tokens[next].hidden && tokens[next].nesting == 0 {
                next += 1;
            }
            if next < tokens.len() {
                let nt = &tokens[next];
                if nt.is("inline") || nt.hidden || (nt.nesting == -1 && nt.tag == t.tag) {
                    need_lf = false;
                }
            }
        }
    }
    out.push_str(if need_lf { ">\n" } else { ">" });
}

pub fn render_inline_as_text(out: &mut String, tokens: &[Token]) {
    for t in tokens {
        match &*t.ttype {
            "text" | "code_inline" | "html_inline" | "html_block" => out.push_str(&t.content),
            "image" => {
                if let Some(c) = &t.children {
                    render_inline_as_text(out, c);
                }
            }
            "softbreak" | "hardbreak" => out.push('\n'),
            _ => {}
        }
    }
}

#[inline]
fn render_one(out: &mut String, tokens: &mut [Token], i: usize, md: &MarkdownIt, env: &mut Env) {
    if crate::ext::renders(md, &tokens[i].ttype) {
        let mut default_html = String::new();
        render_default(&mut default_html, tokens, i, md, env);
        out.push_str(&crate::ext::render(md, &tokens[i], default_html));
    } else {
        render_default(out, tokens, i, md, env);
    }
}

fn render_default(out: &mut String, tokens: &mut [Token], i: usize, md: &MarkdownIt, env: &mut Env) {
    let br = if md.options.xhtml_out { "<br />\n" } else { "<br>\n" };
    match &*tokens[i].ttype {
        "code_inline" => {
            out.push_str("<code");
            render_attrs(out, &tokens[i]);
            out.push('>');
            escape_html_into(out, &tokens[i].content);
            out.push_str("</code>");
        }
        "code_block" => {
            out.push_str("<pre");
            render_attrs(out, &tokens[i]);
            out.push_str("><code>");
            escape_html_into(out, &tokens[i].content);
            out.push_str("</code></pre>\n");
        }
        "fence" if md.discourse.features.on("code") => dr::fence(out, &tokens[i], md),
        "fence" => fence(out, &tokens[i], md),
        "image" => dr::image(out, tokens, i, md, env),
        "link_open" => dr::link_open(out, tokens, i, md),
        "hardbreak" => out.push_str(br),
        "softbreak" => out.push_str(if md.options.breaks { br } else { "\n" }),
        "text" => escape_html_into(out, &tokens[i].content),
        "html_block" | "html_inline" => out.push_str(&tokens[i].content),
        "html_raw" => dr::html_raw(out, &tokens[i], env),
        "table_open" if md.discourse.features.on("table") => out.push_str("<div class=\"md-table\">\n<table>\n"),
        "table_close" if md.discourse.features.on("table") => out.push_str("</table>\n</div>"),
        "blockquote_open" if md.discourse.features.on("quotes") => {
            render_token(out, tokens, i, md);
            if tokens[i].attr_get("data-ai-generated") == Some("true") {
                out.push_str(&dr::ai_badge(md));
            }
        }
        _ => render_token(out, tokens, i, md),
    }
}

/// markdown-it's `fence` renderer, without a highlighter.
fn fence(out: &mut String, t: &Token, md: &MarkdownIt) {
    let info = if t.info.is_empty() { String::new() } else { js_trim(&unescape_all(&t.info)).to_string() };
    out.push_str("<pre><code");
    if info.is_empty() {
        render_attrs(out, t);
    } else {
        let lang = info.split(is_js_space).next().unwrap_or("");
        let class = format!("{}{lang}", md.options.lang_prefix);
        let mut attrs = t.attrs.clone();
        match attrs.iter_mut().find(|(k, _)| k == "class") {
            Some((_, v)) => {
                v.push(' ');
                v.push_str(&class);
            }
            None => attrs.push(("class".into(), class)),
        }
        for (n, v) in &attrs {
            out.push(' ');
            escape_html_into(out, n);
            out.push_str("=\"");
            escape_html_into(out, v);
            out.push('"');
        }
    }
    out.push('>');
    escape_html_into(out, &t.content);
    out.push_str("</code></pre>\n");
}

pub fn render(md: &MarkdownIt, tokens: &mut [Token], env: &mut Env) -> String {
    let mut out = String::with_capacity(tokens.len() * 16);
    for i in 0..tokens.len() {
        if tokens[i].is("inline") {
            let mut children = tokens[i].children.take().unwrap_or_default();
            for j in 0..children.len() {
                render_one(&mut out, &mut children, j, md, env);
            }
            tokens[i].children = Some(children);
        } else {
            render_one(&mut out, tokens, i, md, env);
        }
    }
    out
}
