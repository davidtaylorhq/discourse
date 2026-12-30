use super::token::Token;
use super::utils::*;
use super::{Env, MarkdownIt};

pub struct StateCore<'a> {
    pub src: String,
    pub tokens: Vec<Token>,
    pub md: &'a MarkdownIt,
    pub env: &'a mut Env,
    pub inline_mode: bool,
}

pub fn normalize(state: &mut StateCore) {
    if state.src.contains('\r') || state.src.contains('\0') {
        state.src = state.src.replace("\r\n", "\n").replace('\r', "\n").replace('\0', "\u{FFFD}");
    }
}

pub fn block(state: &mut StateCore) {
    if state.inline_mode {
        let mut t = Token::new("inline", "", 0);
        t.content = state.src.clone();
        t.map = Some([0, 1]);
        t.children = Some(Vec::new());
        state.tokens.push(t);
    } else {
        let src = std::mem::take(&mut state.src);
        super::block::parse(&src, state.md, state.env, &mut state.tokens);
        state.src = src;
    }
}

pub fn strip_references(state: &mut StateCore) {
    state.tokens.retain(|t| !t.is("reference_definition"));
}

pub fn inline(state: &mut StateCore) {
    let md = state.md;
    state.env.start_reference_budget(&state.src);
    for tok in state.tokens.iter_mut() {
        if tok.is("inline") {
            let Token { content, children, .. } = tok;
            let children = children.get_or_insert_with(Vec::new);
            super::inline::parse(content, md, state.env, children);
        }
    }
}

pub fn linkify(state: &mut StateCore) {
    let md = state.md;
    if !md.options.linkify {
        return;
    }
    for j in 0..state.tokens.len() {
        if !state.tokens[j].is("inline") || !md.linkify.test(&state.tokens[j].content) {
            continue;
        }
        let tokens = state.tokens[j].children.take().unwrap_or_default();
        let mut replacements: Vec<(usize, Vec<Token>)> = Vec::new();
        let mut html_link_level = 0;
        let mut i = tokens.len() as isize - 1;
        while i >= 0 {
            let cur = &tokens[i as usize];
            if cur.is("link_close") {
                i -= 1;
                while tokens[i as usize].level != cur.level && !tokens[i as usize].is("link_open") {
                    i -= 1;
                }
                i -= 1;
                continue;
            }
            if cur.is("html_inline") {
                if super::inline::is_link_open(&cur.content) && html_link_level > 0 {
                    html_link_level -= 1;
                }
                if super::inline::is_link_close(&cur.content) {
                    html_link_level += 1;
                }
            }
            if html_link_level > 0 {
                i -= 1;
                continue;
            }
            // `find_all` finds a link exactly when `test` does.
            let mut links = if cur.is("text") { md.linkify.find_all(&cur.content) } else { Vec::new() };
            if !links.is_empty() {
                let text = &cur.content;
                if !links.is_empty() && links[0].index == 0 && i > 0 && tokens[i as usize - 1].is("text_special") {
                    links.remove(0);
                }
                let mut nodes = Vec::new();
                let mut level = cur.level;
                let mut last_pos = 0;
                for l in &links {
                    let full = md.normalize_link(&l.url);
                    if !md.validate_link(&full) {
                        continue;
                    }
                    let url_text = if l.schema.is_empty() {
                        let t = md.normalize_link_text(&format!("http://{}", l.text));
                        t.strip_prefix("http://").map(|s| s.to_string()).unwrap_or(t)
                    } else if l.schema == "mailto:" && !l.text.to_ascii_lowercase().starts_with("mailto:") {
                        let t = md.normalize_link_text(&format!("mailto:{}", l.text));
                        t.strip_prefix("mailto:").map(|s| s.to_string()).unwrap_or(t)
                    } else {
                        md.normalize_link_text(&l.text)
                    };
                    if l.index > last_pos {
                        let mut t = Token::text(&text[last_pos..l.index]);
                        t.level = level;
                        nodes.push(t);
                    }
                    let mut o = Token::new("link_open", "a", 1);
                    o.attrs = vec![("href".into(), full)];
                    o.level = level;
                    level += 1;
                    o.markup = "linkify".into();
                    o.info = "auto".into();
                    nodes.push(o);
                    let mut t = Token::text(url_text);
                    t.level = level;
                    nodes.push(t);
                    let mut c = Token::new("link_close", "a", -1);
                    level -= 1;
                    c.level = level;
                    c.markup = "linkify".into();
                    c.info = "auto".into();
                    nodes.push(c);
                    last_pos = l.last_index;
                }
                if last_pos < text.len() {
                    let mut t = Token::text(&text[last_pos..]);
                    t.level = level;
                    nodes.push(t);
                }
                replacements.push((i as usize, nodes));
            }
            i -= 1;
        }
        state.tokens[j].children = Some(replace_tokens(tokens, replacements));
    }
}

/// Puts new tokens in place of single ones, given as (index, new tokens) from the last index to the first.
pub fn replace_tokens(tokens: Vec<Token>, mut replacements: Vec<(usize, Vec<Token>)>) -> Vec<Token> {
    if replacements.is_empty() {
        return tokens;
    }
    let mut out = Vec::with_capacity(tokens.len() + replacements.iter().map(|r| r.1.len()).sum::<usize>());
    for (idx, t) in tokens.into_iter().enumerate() {
        match replacements.pop_if(|r| r.0 == idx) {
            Some((_, new)) => out.extend(new),
            None => out.push(t),
        }
    }
    out
}

/// Joins two adjacent text tokens in the second one. Appending keeps a long run of joins linear.
pub fn join_into_next(tokens: &mut [Token], i: usize) {
    let mut text = std::mem::take(&mut tokens[i].content);
    text.push_str(&tokens[i + 1].content);
    tokens[i + 1].content = text;
}

/// markdown-it's own `replacements` rule; Discourse replaces it (see
/// `discourse::typographer`), so this one only runs without Discourse.
/// markdown-it's `replacements`, which Discourse replaces unless `custom-typographer-replacements` is off.
pub fn replacements(state: &mut StateCore) {
    use std::sync::LazyLock;
    static RARE: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"\+-|\.\.|\?\?\?\?|!!!!|,,|--").unwrap());
    static SCOPED: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"(?i)\((c|tm|r)\)").unwrap());
    static RARE_STEPS: LazyLock<Vec<(fancy_regex::Regex, &'static str)>> = LazyLock::new(|| {
        let f = |p: &str| fancy_regex::Regex::new(p).unwrap();
        vec![
            (f(r"\+-"), "±"),
            (f(r"\.{2,}"), "…"),
            (f(r"([?!])…"), "$1.."),
            (f(r"([?!]){4,}"), "$1$1$1"),
            (f(r",{2,}"), ","),
            (f(r"(?m)(^|[^-])---(?=[^-]|$)"), "$1\u{2014}"),
            (f(r"(?m)(^|[\s\x{feff}])--(?=[\s\x{feff}]|$)"), "$1\u{2013}"),
            (f(r"(?m)(^|[^-\s\x{feff}])--(?=[^-\s\x{feff}]|$)"), "$1\u{2013}"),
        ]
    });
    if !state.md.options.typographer {
        return;
    }
    let walk = |children: &mut Vec<Token>, f: &dyn Fn(&str) -> Option<String>| {
        let mut inside_autolink = 0;
        for c in children.iter_mut().rev() {
            if c.is("text") && inside_autolink == 0 {
                if let Some(v) = f(&c.content) {
                    c.content = v;
                }
            }
            if c.is("link_open") && c.info == "auto" {
                inside_autolink -= 1;
            }
            if c.is("link_close") && c.info == "auto" {
                inside_autolink += 1;
            }
        }
    };
    for t in state.tokens.iter_mut().rev() {
        if !t.is("inline") {
            continue;
        }
        let scoped = SCOPED.is_match(&t.content);
        let rare = RARE.is_match(&t.content);
        let Some(children) = t.children.as_mut() else { continue };
        if scoped {
            walk(children, &|s| {
                Some(
                    SCOPED
                        .replace_all(s, |c: &regex::Captures| match c[1].to_ascii_lowercase().as_str() {
                            "c" => "©",
                            "r" => "®",
                            _ => "™",
                        })
                        .into_owned(),
                )
            });
        }
        if rare {
            walk(children, &|s| RARE.is_match(s).then(|| RARE_STEPS.iter().fold(s.to_string(), |out, (re, rep)| replace_all(re, &out, rep))));
        }
    }
}

/// Replaces every match, with `$1` in `rep` standing for the first group. fancy-regex's own templates check the whole output again at each match.
pub fn replace_all(re: &fancy_regex::Regex, text: &str, rep: &str) -> String {
    re.replace_all(text, |c: &fancy_regex::Captures| rep.replace("$1", c.get(1).map_or("", |m| m.as_str()))).into_owned()
}

fn punct_code(c: u32) -> bool {
    is_md_ascii_punct(c) || is_punct_code(c)
}

fn process_inlines(tokens: &mut [Token], md: &MarkdownIt) {
    struct Item {
        token_idx: usize,
        content_pos: usize,
        single: bool,
        level: i32,
        prev_same: isize,
    }
    let mut stack: Vec<Item> = Vec::new();
    let (mut head_single, mut head_double): (isize, isize) = (-1, -1);
    let mut repl: std::collections::BTreeMap<usize, Vec<(usize, String)>> = Default::default();
    let truncate = |stack: &mut Vec<Item>, hs: &mut isize, hd: &mut isize, len: usize| {
        while stack.len() > len {
            let it = stack.pop().unwrap();
            if it.single {
                *hs = it.prev_same;
            } else {
                *hd = it.prev_same;
            }
        }
    };
    for i in 0..tokens.len() {
        let this_level = tokens[i].level;
        let mut j = stack.len() as isize - 1;
        while j >= 0 {
            if stack[j as usize].level <= this_level {
                break;
            }
            j -= 1;
        }
        truncate(&mut stack, &mut head_single, &mut head_double, (j + 1) as usize);
        if !tokens[i].is("text") {
            continue;
        }
        let text = tokens[i].content.as_str();
        let tb = text.as_bytes();
        let max = tb.len();
        let mut pos = 0;
        'outer: while pos < max {
            let Some(off) = tb[pos..].iter().position(|&c| c == b'\'' || c == b'"') else { break };
            let t_index = pos + off;
            let mut can_open = true;
            let mut can_close = true;
            pos = t_index + 1;
            let is_single = tb[t_index] == b'\'';
            let mut last_char = 0x20u32;
            if t_index >= 1 {
                last_char = unit_before(text, t_index);
            } else {
                let mut k = i as isize - 1;
                while k >= 0 {
                    let tk = &tokens[k as usize];
                    if tk.is("softbreak") || tk.is("hardbreak") {
                        break;
                    }
                    if tk.content.is_empty() {
                        k -= 1;
                        continue;
                    }
                    last_char = unit_before(&tk.content, tk.content.len());
                    break;
                }
            }
            let mut next_char = 0x20u32;
            if pos < max {
                next_char = unit_at(text, pos);
            } else {
                for k in i + 1..tokens.len() {
                    let tk = &tokens[k];
                    if tk.is("softbreak") || tk.is("hardbreak") {
                        break;
                    }
                    if tk.content.is_empty() {
                        continue;
                    }
                    next_char = unit_at(&tk.content, 0);
                    break;
                }
            }
            let lp = punct_code(last_char);
            let np = punct_code(next_char);
            let lw = is_white_space(last_char);
            let nw = is_white_space(next_char);
            if nw {
                can_open = false;
            } else if np && !(lw || lp) {
                can_open = false;
            }
            if lw {
                can_close = false;
            } else if lp && !(nw || np) {
                can_close = false;
            }
            if next_char == 0x22 && tb[t_index] == b'"' && (0x30..=0x39).contains(&last_char) {
                can_close = false;
                can_open = false;
            }
            if can_open && can_close {
                can_open = lp;
                can_close = np;
            }
            if !can_open && !can_close {
                if is_single {
                    repl.entry(i).or_default().push((t_index, "\u{2019}".into()));
                }
                continue;
            }
            if can_close {
                let j = if is_single { head_single } else { head_double };
                if j >= 0 && stack[j as usize].level == this_level {
                    let item = &stack[j as usize];
                    let (open_q, close_q) =
                        if is_single { (&md.options.quotes[2], &md.options.quotes[3]) } else { (&md.options.quotes[0], &md.options.quotes[1]) };
                    repl.entry(i).or_default().push((t_index, close_q.clone()));
                    repl.entry(item.token_idx).or_default().push((item.content_pos, open_q.clone()));
                    truncate(&mut stack, &mut head_single, &mut head_double, j as usize);
                    continue 'outer;
                }
            }
            if can_open {
                if stack.len() >= 1000 {
                    return;
                }
                stack.push(Item {
                    token_idx: i,
                    content_pos: t_index,
                    single: is_single,
                    level: this_level,
                    prev_same: if is_single { head_single } else { head_double },
                });
                if is_single {
                    head_single = stack.len() as isize - 1;
                } else {
                    head_double = stack.len() as isize - 1;
                }
            } else if can_close && is_single {
                repl.entry(i).or_default().push((t_index, "\u{2019}".into()));
            }
        }
    }
    for (idx, mut list) in repl {
        list.sort_by_key(|r| r.0);
        let s = &tokens[idx].content;
        let mut out = String::with_capacity(s.len() + 8);
        let mut last = 0;
        for (p, ch) in list {
            out.push_str(&s[last..p]);
            out.push_str(&ch);
            last = p + 1;
        }
        out.push_str(&s[last..]);
        tokens[idx].content = out;
    }
}

pub fn smartquotes(state: &mut StateCore) {
    let md = state.md;
    if !md.options.typographer {
        return;
    }
    for blk in (0..state.tokens.len()).rev() {
        let t = &mut state.tokens[blk];
        if !t.is("inline") || !t.content.contains(['\'', '"']) {
            continue;
        }
        if let Some(children) = t.children.as_mut() {
            process_inlines(children, md);
        }
    }
}

fn join_text(tokens: &mut Vec<Token>) {
    let max = tokens.len();
    let mut last = 0;
    for curr in 0..max {
        if tokens[curr].is("text") && curr + 1 < max && tokens[curr + 1].is("text") {
            join_into_next(tokens, curr);
        } else {
            if curr != last {
                tokens.swap(last, curr);
            }
            last += 1;
        }
    }
    tokens.truncate(last);
}

pub fn text_join(state: &mut StateCore) {
    for blk in state.tokens.iter_mut() {
        if !blk.is("inline") {
            continue;
        }
        let Some(tokens) = blk.children.as_mut() else { continue };
        for t in tokens.iter_mut() {
            if t.is("text_special") {
                t.ttype = "text".into();
            }
            if let Some(ch) = t.children.as_mut() {
                for c in ch.iter_mut() {
                    if c.is("text_special") {
                        c.ttype = "text".into();
                    }
                }
                join_text(ch);
            }
        }
        join_text(tokens);
    }
}
