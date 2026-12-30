//! plugins/poll/assets/javascripts/lib/discourse-markdown/poll.js

use crate::prelude::*;
use md5::{Digest, Md5};
use pretty_text_engine::mdit::utils::js_trim;

const DATA_PREFIX: &str = "data-poll-";
const DEFAULT_MAXIMUM_OPTIONS: i64 = 20;
const ALLOWED_ATTRIBUTES: &[&str] = &["chartType", "close", "groups", "max", "min", "name", "order", "public", "results", "status", "step", "type", "dynamic"];

pub struct Poll {
    voters: String,
    enabled: bool,
    maximum_options: Option<i64>,
}

/// JavaScript's `parseInt(s, 10)`.
fn parse_int(s: &str) -> Option<i64> {
    let t = js_trim(s);
    let (neg, digits) = match t.as_bytes().first() {
        Some(b'-') => (true, &t[1..]),
        Some(b'+') => (false, &t[1..]),
        _ => (false, t),
    };
    let n: String = digits.chars().take_while(|c| c.is_ascii_digit()).collect();
    let v: i64 = n.get(..n.len().min(18))?.parse().ok()?;
    Some(if neg { -v } else { v })
}

/// `JSON.stringify(s)`.
fn json_string(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn md5_hex(s: &str) -> String {
    Md5::digest(s.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

fn encode_attrs(attrs: &[(String, String)]) -> String {
    attrs.iter().map(|(k, v)| format!("{k}\u{1f}{v}")).collect::<Vec<_>>().join("\u{1e}")
}

fn decode_attrs(s: &str) -> Vec<(String, String)> {
    s.split('\u{1e}').filter(|x| !x.is_empty()).filter_map(|kv| kv.split_once('\u{1f}')).map(|(k, v)| (k.to_string(), v.to_string())).collect()
}

fn get<'a>(attrs: &'a [(String, String)], k: &str) -> Option<&'a str> {
    attrs.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str())
}

fn with_class(kind: &str, tag: &str, nesting: i8, class: &str) -> Token {
    Token::block(kind, tag, nesting).with_attr("class", class)
}

fn number_list_items(tokens: &mut Vec<Token>, min: i64, max: i64, step: i64, maximum_options: i64) {
    tokens.push(Token::new("bullet_list_open", "ul", 1));
    let mut i = min;
    let mut count = 0;
    while i <= max && count < maximum_options + 1 {
        tokens.push(Token::new("list_item_open", "li", 1));
        tokens.push(Token { hidden: true, ..Token::new("paragraph_open", "p", 1) });
        tokens.push(Token::text(i.to_string()));
        tokens.push(Token { hidden: true, ..Token::new("paragraph_close", "p", -1) });
        tokens.push(Token::new("list_item_close", "li", -1));
        i += step;
        count += 1;
    }
    tokens.push(Token::new("bullet_list_close", "ul", -1));
}

fn poll_container(out: &mut Vec<Token>, title: Vec<Token>, mut items: Vec<Token>) {
    out.push(with_class("poll_container_open", "div", 1, "poll-container"));
    if !title.is_empty() {
        out.push(with_class("poll_title_open", "div", 1, "poll-title"));
        out.extend(title);
        out.push(Token::block("poll_title_close", "div", -1));
    }
    for i in 0..items.len() {
        if items[i].kind != "list_item_open" {
            continue;
        }
        let Some(close) = (i + 1..items.len()).find(|&j| items[j].kind == "list_item_close") else { continue };
        let text = items[i..=close].iter().filter(|t| t.kind == "text" || t.kind == "inline").map(|t| t.content.as_str()).collect::<Vec<_>>().join(" ");
        let hash = md5_hex(&format!("[{}]", json_string(&text)));
        items[i].attrs.push((format!("{DATA_PREFIX}option-id"), hash));
    }
    out.extend(items);
    out.push(Token::block("poll_container_close", "div", -1));
}

fn poll_info(out: &mut Vec<Token>, voters: &str) {
    out.push(with_class("poll_info_open", "div", 1, "poll-info"));
    out.push(with_class("poll_info_counts_open", "div", 1, "poll-info_counts"));
    out.push(with_class("poll_info_counts_count_open", "div", 1, "poll-info_counts-count"));
    out.push(Token { block: false, ..with_class("poll_info_number_open", "span", 1, "info-number") });
    out.push(Token { content: "0".into(), ..Token::block("text", "", 0) });
    out.push(Token::block("poll_info_number_close", "span", -1));
    out.push(Token { block: false, ..with_class("poll_info_label_open", "span", 1, "info-label") });
    out.push(Token { content: voters.to_string(), ..Token::block("text", "", 0) });
    out.push(Token::block("poll_info_label_close", "span", -1));
    out.push(Token::block("poll_info_counts_count_close", "div", -1));
    out.push(Token::block("poll_info_counts_close", "div", -1));
    out.push(Token::block("poll_info_close", "div", -1));
}

impl Extension for Poll {
    const REQUIREMENTS: Requirements = Requirements { settings: &["poll_enabled", "poll_maximum_options"], translations: &["poll.voters"] };

    fn new(s: Settings, t: Vec<String>) -> Poll {
        let enabled = setting(&s, "poll_enabled");
        Poll {
            voters: t.into_iter().next().unwrap_or_default(),
            enabled: matches!(enabled, SettingValue::None) || enabled.truthy(),
            maximum_options: match setting(&s, "poll_maximum_options") {
                SettingValue::Integer(i) => Some(*i),
                SettingValue::Text(t) => parse_int(t),
                _ => None,
            },
        }
    }
}

impl Plugin for Poll {
    fn register(&self) -> Registration {
        let mut r = Registration::new("poll", self.enabled).allow(&[
            "a.button.cast-votes",
            "a.button.toggle-results",
            "div.poll-buttons",
            "div.poll-container",
            "div.poll-info_counts-count",
            "div.poll-info_counts",
            "div.poll-info",
            "div.poll-title",
            "div.poll",
            "div[data-*]",
            "li[data-*]",
            "span.info-label",
            "span.info-number",
            "span.info-text",
        ]);
        r.bbcode.push(BbcodeRule { track: vec!["poll_open".into(), "poll_close".into()], ..BbcodeRule::new("poll", true, BbcodeMode::Hooks(true)) });
        r
    }

    fn bbcode_open(&self, tag: BbcodeTag, counts: Vec<u32>) -> Vec<Token> {
        if counts[0] > counts[1] {
            return Vec::new();
        }
        // `{ name: "poll", status: "open", ...attrs }`
        let mut attrs: Vec<(String, String)> = vec![("name".into(), "poll".into()), ("status".into(), "open".into())];
        for (k, v) in tag.attrs {
            match attrs.iter_mut().find(|(n, _)| *n == k) {
                Some(e) => e.1 = v,
                None => attrs.push((k, v)),
            }
        }
        vec![Token { meta: Some(encode_attrs(&attrs)), ..Token::block("poll_open", "div", 1) }]
    }

    fn bbcode_close(&self, _: BbcodeTag, mut opener: Token, mut items: Vec<Token>) -> CloseResult {
        if opener.kind != "poll_open" {
            return CloseResult::Append(Vec::new());
        }
        let attrs = decode_attrs(opener.meta.as_deref().unwrap_or(""));
        let mut title = Vec::new();
        if items.first().is_some_and(|t| t.kind == "heading_open")
            && let Some(idx) = items.iter().position(|t| t.kind == "heading_close")
        {
            let mut head: Vec<Token> = items.drain(..=idx).collect();
            head.pop();
            head.remove(0);
            title = head;
        }
        if get(&attrs, "type") == Some("number") {
            let mut min = get(&attrs, "min").and_then(parse_int);
            let mut max = get(&attrs, "max").and_then(parse_int);
            let mut step = get(&attrs, "step").and_then(parse_int);
            let maximum = self.maximum_options.filter(|&m| m >= 1).unwrap_or(DEFAULT_MAXIMUM_OPTIONS);
            let min = *min.get_or_insert(1);
            let max = *max.get_or_insert(maximum);
            let step = match step.take() {
                Some(s) if s >= 1 => s,
                _ => 1,
            };
            if !items.is_empty() {
                return CloseResult::Replace(items);
            } else if min <= max {
                number_list_items(&mut items, min, max, step, maximum);
            }
        }
        opener.attrs.push(("class".into(), "poll".into()));
        for n in ALLOWED_ATTRIBUTES {
            if let Some(v) = get(&attrs, n).filter(|v| !v.is_empty()) {
                opener.attrs.push((format!("{DATA_PREFIX}{n}"), v.to_string()));
            }
        }
        let mut out = vec![opener];
        if items.first().is_some_and(|t| !t.kind.ends_with("_list_open")) {
            return CloseResult::Replace(out);
        }
        poll_container(&mut out, title, items);
        poll_info(&mut out, &self.voters);
        out.push(Token::block("poll_close", "div", -1));
        CloseResult::Replace(out)
    }
}
