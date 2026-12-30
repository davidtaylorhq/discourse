//! A port of linkify-it 6.1.0 with the options Discourse uses
//! (`fuzzyLink: true`, custom TLD list).

use crate::cache::Cache;
use crate::gen::unicode_tables::UC_P;
use crate::mdit::utils::utf16_to_byte;
use fancy_regex::{Regex, RegexBuilder};
use std::sync::{Arc, OnceLock};

pub struct Match {
    pub schema: String,
    pub index: usize,
    pub last_index: usize,
    pub text: String,
    pub url: String,
}

struct Res {
    /// The characters that may come right before a schema, sorted ranges.
    schema_prefix: Vec<(u32, u32)>,
    http_validator: Regex,
    relative_validator: Regex,
    mailto_validator: Regex,
    /// A lookaround-free prefix of the fuzzy link pattern; it finds candidate starts fast.
    fuzzy_link_start: regex::Regex,
    fuzzy_link_anchored: Regex,
    fuzzy_mail_anchored: Regex,
    mail_name_validator: Regex,
}

pub struct LinkifyIt {
    /// `None` for linkify-it's default list.
    tlds: Option<Vec<String>>,
    pub fuzzy_link: bool,
    pub fuzzy_email: bool,
    /// Built on first use, so a TLD list that `set_tlds` replaces is never compiled.
    re: OnceLock<Arc<Res>>,
}

fn cls(c: u32) -> String {
    format!("\\x{{{c:x}}}")
}

fn ranges_body(r: &[(u32, u32)]) -> String {
    let mut s = String::new();
    for &(a, b) in r {
        if a == b {
            s.push_str(&cls(a));
        } else {
            s.push_str(&cls(a));
            s.push('-');
            s.push_str(&cls(b));
        }
    }
    s
}

const Z_SET: &[(u32, u32)] =
    &[(0x20, 0x20), (0xA0, 0xA0), (0x1680, 0x1680), (0x2000, 0x200A), (0x2028, 0x2029), (0x202F, 0x202F), (0x205F, 0x205F), (0x3000, 0x3000)];
const CC_SET: &[(u32, u32)] = &[(0x0, 0x1F), (0x7F, 0x9F)];
const TS_SET: &[(u32, u32)] = &[(0x3C, 0x3C), (0x3E, 0x3E), (0xFF5C, 0xFF5C)];

fn union(sets: &[&[(u32, u32)]]) -> Vec<(u32, u32)> {
    let mut v: Vec<(u32, u32)> = sets.iter().flat_map(|s| s.iter().copied()).collect();
    v.sort();
    let mut out: Vec<(u32, u32)> = Vec::new();
    for (a, b) in v {
        if let Some(l) = out.last_mut() {
            if a <= l.1 + 1 {
                l.1 = l.1.max(b);
                continue;
            }
        }
        out.push((a, b));
    }
    out
}

fn minus(set: &[(u32, u32)], chars: &str) -> Vec<(u32, u32)> {
    let mut out = set.to_vec();
    for c in chars.chars() {
        let c = c as u32;
        let mut next = Vec::new();
        for (a, b) in out {
            if c < a || c > b {
                next.push((a, b));
                continue;
            }
            if a < c {
                next.push((a, c - 1));
            }
            if c < b {
                next.push((c + 1, b));
            }
        }
        out = next;
    }
    out
}

fn build(tlds: &[String]) -> Res {
    let zpcc_set = union(&[Z_SET, UC_P, CC_SET]);
    let zcc_b = ranges_body(&union(&[Z_SET, CC_SET]));
    let zpcc_b = ranges_body(&zpcc_set);
    let ts_b = ranges_body(TS_SET);
    let tszpcc_b = ranges_body(&union(&[TS_SET, &zpcc_set]));
    let pseudo = format!("[^{tszpcc_b}]");

    let nested = |o: &str, c: &str| {
        let atom = format!("[^{zcc_b}{o}{c}]");
        let mut pair = format!("{o}{atom}{{0,1000}}{c}");
        for _ in 2..=4 {
            pair = format!("{o}(?:{atom}|{pair}){{0,1000}}{c}");
        }
        pair
    };
    let ipv4 = r"(?:(?:25[0-5]|2[0-4][0-9]|1[0-9]{2}|[1-9][0-9]|[0-9])[.]){3}(?:25[0-5]|2[0-4][0-9]|1[0-9]{2}|[1-9][0-9]|[0-9])";
    let h16 = "[0-9A-Fa-f]{1,4}";
    let ls32 = format!("(?:(?:{h16}:{h16})|{ipv4})");
    let ipv6 = format!(
        "(?:(?:{h16}:){{6}}{ls32}|::(?:{h16}:){{5}}{ls32}|(?:{h16})?::(?:{h16}:){{4}}{ls32}|(?:(?:{h16}:){{0,1}}{h16})?::(?:{h16}:){{3}}{ls32}|(?:(?:{h16}:){{0,2}}{h16})?::(?:{h16}:){{2}}{ls32}|(?:(?:{h16}:){{0,3}}{h16})?::{h16}:{ls32}|(?:(?:{h16}:){{0,4}}{h16})?::{ls32}|(?:(?:{h16}:){{0,5}}{h16})?::{h16}|(?:(?:{h16}:){{0,6}}{h16})?::)"
    );
    let ipv6_url_host = format!(r"\[{ipv6}\]");
    let ipv6_mail_host = format!(r"\[IPv6:{ipv6}\]");
    let port = r"(?::(?:6(?:[0-4][0-9]{3}|5(?:[0-4][0-9]{2}|5(?:[0-2][0-9]|3[0-5])))|[1-5]?[0-9]{1,4}))?";
    let host_term = format!(r"(?=$|[{tszpcc_b}])(?!-|_|:[0-9]|\.-|\.(?!$|[{zpcc_b}]))");
    let path = format!(
        concat!(
            r"(?:[/?#](?:{b1}|{b2}|{b3}|",
            r#""[^{zcc_b}"]{{1,100}}"|'[^{zcc_b}']{{1,100}}'|'(?=[^{tszpcc_b}]|-)|"#,
            r"\.{{2,20}}:?[a-zA-Z0-9%/&]|\.(?=[^{zcc_b}.])|\-{{1,20}}|,(?=[^{zcc_b}])|;(?=[^{zcc_b}])|",
            r"!{{1,20}}(?=[^{zcc_b}!])|\?(?=[^{zcc_b}?])|[\\/:%@#&=_~*]|[^{tszpcc_b}]){{1,10000}}|/)?"
        ),
        b1 = nested(r"\[", r"\]"),
        b2 = nested(r"\(", r"\)"),
        b3 = nested(r"\{", r"\}"),
        zcc_b = zcc_b,
        tszpcc_b = tszpcc_b,
    );
    let mail_chars = r"\-!#$%&'*+/=?^_`{|}~a-zA-Z0-9";
    let mail_name = format!(r"[{mail_chars}](?:[{mail_chars}]|[.](?=[{mail_chars}])){{0,63}}");
    let xn = r"xn--[a-z0-9\-]{1,59}";
    let mut tl: Vec<String> = tlds.to_vec();
    tl.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
    tl.dedup();
    tl.reverse();
    let tl: Vec<String> = tl.iter().map(|t| fancy_escape(t)).collect();
    let tld = format!("{}|{xn}", if tl.is_empty() { "$#none#$".to_string() } else { tl.join("|") });
    let pseudo_dash = format!("[^{}]", ranges_body(&minus(&union(&[TS_SET, &zpcc_set]), "-")));
    let pseudo_dash_dot = format!("[^{}]", ranges_body(&minus(&union(&[TS_SET, &zpcc_set]), "-.")));
    let domain_root = format!("(?:{xn}|{pseudo}{{1,63}})");
    let domain = format!("(?:{xn}|(?:{pseudo})|(?:{pseudo}{pseudo_dash}{{0,61}}{pseudo}))");
    let url_host_port = format!(r"(?:{ipv6_url_host}|(?:(?:(?:{domain})\.){{0,10}}{domain})){port}{host_term}");
    let fuzzy_url_host_port = format!(r"(?:(?:(?:(?:{domain})\.){{1,10}}(?:{tld}))){host_term}");
    let mail_host = format!(r"(?:{ipv6_mail_host}|(?:(?:(?:{domain})\.){{0,4}}{domain})){host_term}");
    let fuzzy_mail_host = format!(r"(?:{ipv6_mail_host}|(?:(?:(?:{domain})[.]){{1,4}}{domain_root})){host_term}");
    let schema_prefix = minus(&union(&[TS_SET, &zpcc_set]), "_");
    let link_prefix = ranges_body(&minus(
        &union(&[&[(0x24, 0x24), (0x2B, 0x2B), (0x3C, 0x3E), (0x5E, 0x5E), (0x60, 0x60), (0x7C, 0x7C), (0xFF5C, 0xFF5C)], &zpcc_set]),
        ".:/-_@",
    ));

    let b = |s: &str| {
        RegexBuilder::new(s)
            .delegate_size_limit(1 << 28)
            .delegate_dfa_size_limit(1 << 28)
            .backtrack_limit(10_000_000)
            .build()
            .unwrap_or_else(|e| panic!("linkify regex: {e}"))
    };
    let _ = ts_b;
    // The empty alternative ends a failed match at once; without it, fancy-regex retries `^` at every later position.
    let anchored = |s: &str| b(&format!("(?i)^(?:{s}|)"));
    Res {
        schema_prefix,
        http_validator: anchored(&format!("//{url_host_port}{path}")),
        relative_validator: anchored(&format!(r"(?:localhost|{ipv6_url_host}|(?:(?:{domain})[.]){{1,10}}{domain_root}){port}{host_term}{path}")),
        mailto_validator: anchored(&format!("{mail_name}@{mail_host}")),
        // A superset of the fuzzy link starts: labels of any length and count, up to the first `.tld`.
        fuzzy_link_start: regex::RegexBuilder::new(&format!(r"(?i)(^|[{link_prefix}]){pseudo}{pseudo_dash_dot}*?\.(?:{tld})"))
            .size_limit(1 << 28)
            .dfa_size_limit(1 << 28)
            .build()
            .unwrap(),
        fuzzy_link_anchored: anchored(&format!(r"(^|[{link_prefix}])(?:(?![$+<=>^`|\x{{ff5c}}]){fuzzy_url_host_port}{path})")),
        fuzzy_mail_anchored: anchored(&format!("@{fuzzy_mail_host}")),
        mail_name_validator: b(&format!(r#"(?:^|[{ts}]|"|\(|[{zcc_b}])({mail_name})$"#, ts = ranges_body(TS_SET))),
    }
}

fn fancy_escape(s: &str) -> String {
    let mut o = String::new();
    for c in s.chars() {
        if ".?*+^$[]\\(){}|-#&~".contains(c) {
            o.push('\\');
        }
        o.push(c);
    }
    o
}

/// linkify-it's `maxLength`: how far a link with a schema is looked for.
const MAX_LENGTH: usize = 10000;

/// More than the eleven labels of a fuzzy link can hold, with the dots and the character before them.
const MAX_HOST_CHARS: usize = 800;

static CACHE: Cache<Vec<String>, Arc<Res>> = Cache::new(16);

fn default_tlds() -> Vec<String> {
    let mut r: Vec<String> = "biz|com|edu|gov|net|org|pro|web|xxx|aero|asia|coop|info|museum|name|shop|рф".split('|').map(String::from).collect();
    let two = "a:cdefgilmnoqrstuwxz|b:abdefghijmnorstvwyz|c:acdfghiklmnoruvwxyz|d:ejkmoz|e:cegrstu|f:ijkmor|g:abdefghilmnpqrstuwy|h:kmnrtu|i:delmnoqrst|j:emop|k:eghimnprwyz|l:abcikrstuvy|m:acdeghklmnopqrstuvwxyz|n:acefgilopruz|o:m|p:aefghklmnrstwy|q:a|r:eosuw|s:abcdeghijklmnortuvxyz|t:cdfghjklmnortvwz|u:agksyz|v:aceginu|w:fs|y:et|z:amw";
    for item in two.split('|') {
        let (p, rest) = item.split_once(':').unwrap();
        for c in rest.chars() {
            r.push(format!("{p}{c}"));
        }
    }
    r
}

fn compiled(tlds: &[String]) -> Arc<Res> {
    CACHE.get(tlds).unwrap_or_else(|| {
        let r = Arc::new(build(tlds));
        CACHE.insert(tlds.to_vec(), r.clone());
        r
    })
}

/// The end of the schema that starts at `i`, as `(?i)http:|https:|ftp:|//|mailto:` would match it.
fn schema_end(b: &[u8], i: usize) -> Option<usize> {
    ["http:", "https:", "ftp:", "//", "mailto:"]
        .iter()
        .find(|n| b.len() >= i + n.len() && b[i..i + n.len()].eq_ignore_ascii_case(n.as_bytes()))
        .map(|n| i + n.len())
}

/// Byte offset of the start of the `n`th character before `pos`.
fn back_chars(s: &str, pos: usize, n: usize) -> usize {
    let mut p = pos;
    let mut units = 0;
    for c in s[..pos].chars().rev() {
        if units + c.len_utf16() > n {
            break;
        }
        units += c.len_utf16();
        p -= c.len_utf8();
    }
    p
}

impl Default for LinkifyIt {
    fn default() -> Self {
        Self::new()
    }
}

impl LinkifyIt {
    pub fn new() -> Self {
        LinkifyIt { tlds: None, fuzzy_link: false, fuzzy_email: true, re: OnceLock::new() }
    }

    pub fn set_tlds(&mut self, list: Vec<String>) {
        self.tlds = Some(list);
        self.re = OnceLock::new();
    }

    fn re(&self) -> &Res {
        self.re.get_or_init(|| match &self.tlds {
            Some(t) => compiled(t),
            None => compiled(&default_tlds()),
        })
    }

    fn exec_at(re: &Regex, text: &str, pos: usize) -> Option<usize> {
        re.find(&text[pos..]).ok().flatten().map(|m| m.end()).filter(|&end| end > 0)
    }

    fn test_schema_at(&self, text: &str, schema: &str, pos: usize) -> usize {
        let text = &text[..utf16_to_byte(&text[pos..], MAX_LENGTH).map_or(text.len(), |n| pos + n)];
        match schema.to_ascii_lowercase().as_str() {
            "http:" | "https:" | "ftp:" => Self::exec_at(&self.re().http_validator, text, pos).unwrap_or(0),
            // Checked before the pattern runs: in `http://a.com/http://a.com/...` every `//` would scan the rest of the path.
            "//" if text[..pos - 2].ends_with([':', '/']) => 0,
            "//" => Self::exec_at(&self.re().relative_validator, text, pos).unwrap_or(0),
            "mailto:" => Self::exec_at(&self.re().mailto_validator, text, pos).unwrap_or(0),
            _ => 0,
        }
    }

    /// Leftmost fuzzy link at or after `from`: (start, end, prefix length).
    fn fuzzy_link_at(&self, text: &str, mut from: usize) -> Option<(usize, usize, usize)> {
        while from <= text.len() {
            let candidate = self.re().fuzzy_link_start.find_at(text, from)?;
            let s = candidate.start();
            // The first `.tld` is out of reach of this start and of every other one that is as far away.
            if let Some((near, _)) = candidate.as_str().char_indices().rev().nth(MAX_HOST_CHARS).filter(|&(i, _)| i > 0) {
                from = s + near;
                continue;
            }
            // The prefix character at `s` cannot start a domain, so `^` on the slice is safe.
            if let Some((c, m0)) =
                self.re().fuzzy_link_anchored.captures(&text[s..]).ok().flatten().and_then(|c| c.get(0).filter(|m| m.end() > 0).map(|m| (c, m)))
            {
                let g1 = c.get(1).map(|g| g.end() - g.start()).unwrap_or(0);
                return Some((s, s + m0.end(), g1));
            }
            from = s + text[s..].chars().next().map(|c| c.len_utf8()).unwrap_or(1);
        }
        None
    }

    fn fuzzy_mail_at(&self, text: &str, mut from: usize) -> Option<(usize, usize)> {
        while from < text.len() {
            let s = text[from..].find('@')? + from;
            if let Some(len) = Self::exec_at(&self.re().fuzzy_mail_anchored, text, s) {
                return Some((s, s + len));
            }
            from = s + 1;
        }
        None
    }

    fn is_schema_prefix(&self, c: char) -> bool {
        let c = c as u32;
        let r = &self.re().schema_prefix;
        let i = r.partition_point(|&(_, hi)| hi < c);
        i < r.len() && r[i].0 <= c
    }

    /// `(^|[prefix])(schema)` searched from `pos`: (match start, schema start, schema end).
    fn schema_search(&self, text: &str, pos: usize) -> Option<(usize, usize, usize)> {
        let b = text.as_bytes();
        let mut from = pos;
        while from < b.len() {
            let i = memchr::memchr2(b':', b'/', &b[from..])? + from;
            from = i + 1;
            let start = if b[i] == b'/' {
                i
            } else {
                match [4, 5, 3, 6].into_iter().find(|&n| i >= n && schema_end(b, i - n) == Some(i + 1)) {
                    Some(n) => i - n,
                    None => continue,
                }
            };
            let Some(end) = schema_end(b, start) else { continue };
            if start == 0 {
                if pos == 0 {
                    return Some((0, 0, end));
                }
                continue;
            }
            let Some(c) = text[..start].chars().next_back() else { continue };
            let ms = start - c.len_utf8();
            if ms >= pos && self.is_schema_prefix(c) {
                return Some((ms, start, end));
            }
        }
        None
    }

    pub fn test(&self, text: &str) -> bool {
        if text.is_empty() {
            return false;
        }
        let mut pos = 0;
        while pos <= text.len() {
            let Some((_, start, end)) = self.schema_search(text, pos) else { break };
            if self.test_schema_at(text, &text[start..end], end) > 0 {
                return true;
            }
            pos = end;
        }
        if self.fuzzy_link && quick_fuzzy_candidate(text) && self.fuzzy_link_at(text, 0).is_some() {
            return true;
        }
        if self.fuzzy_email && text.contains('@') {
            let mut pos = 0;
            while pos <= text.len() {
                let Some((ms, me)) = self.fuzzy_mail_at(text, pos) else { break };
                let start = back_chars(text, ms, 65);
                if let Ok(true) = self.re().mail_name_validator.is_match(&text[start..ms]) {
                    return true;
                }
                pos = me.max(ms + 1);
            }
        }
        false
    }

    pub fn match_at_start(&self, text: &str) -> Option<Match> {
        if text.is_empty() {
            return None;
        }
        // A match at 0 ends within the first 11 bytes, so the search needn't look further.
        let mut head = text.len().min(11);
        while !text.is_char_boundary(head) {
            head += 1;
        }
        let (ms, start, end) = self.schema_search(&text[..head], 0)?;
        if ms != 0 {
            return None;
        }
        let len = self.test_schema_at(text, &text[start..end], end);
        if len == 0 {
            return None;
        }
        let mut m = Match::new(text, &text[start..end], start, end + len);
        self.normalize(&mut m);
        Some(m)
    }

    fn normalize(&self, m: &mut Match) {
        if m.schema.is_empty() {
            m.url = format!("http://{}", m.url);
        }
        if m.schema == "mailto:" && !m.url.to_ascii_lowercase().starts_with("mailto:") {
            m.url = format!("mailto:{}", m.url);
        }
    }

    /// `match(text)`; returns an empty list when nothing matches.
    pub fn find_all(&self, text: &str) -> Vec<Match> {
        struct Cand {
            schema: String,
            index: usize,
            last: usize,
        }
        let mut result = Vec::new();
        if text.is_empty() {
            return result;
        }
        let mut pos = 0usize;
        let use_fuzzy_link = self.fuzzy_link;
        let use_mail = self.fuzzy_email;
        let (mut link_last, mut mail_last, mut schema_last) = (0usize, 0usize, 0usize);
        let (mut schema_done, mut link_done, mut mail_done) = (false, !use_fuzzy_link, !use_mail);
        let mut fuzzy_link: Option<Cand> = None;
        let mut fuzzy_mail: Option<Cand> = None;
        let mut schema_prefix: Option<Cand> = None;
        let next_pos = |s: usize, e: usize| if e > s { e } else { e + 1 };
        loop {
            let scan_from = if pos == 0 { 0 } else { back_chars(text, pos, 1) };
            if use_mail && !mail_done && fuzzy_mail.as_ref().map(|c| c.index < pos).unwrap_or(true) {
                if mail_last < scan_from {
                    mail_last = scan_from;
                }
                loop {
                    let m = if mail_last <= text.len() { self.fuzzy_mail_at(text, mail_last) } else { None };
                    let Some((ms, me)) = m else {
                        mail_done = true;
                        fuzzy_mail = None;
                        break;
                    };
                    mail_last = next_pos(ms, me);
                    let start = back_chars(text, ms, 65);
                    let name = self.re().mail_name_validator.captures(&text[start..ms]).ok().flatten();
                    let Some(name) = name else { continue };
                    let nlen = name.get(1).unwrap().as_str().len();
                    let c = Cand { schema: "mailto:".into(), index: ms - nlen, last: me };
                    let ok = c.index >= pos;
                    fuzzy_mail = Some(c);
                    if ok {
                        break;
                    }
                    if mail_last < scan_from {
                        mail_last = scan_from;
                    }
                }
            }
            if use_fuzzy_link && !link_done && fuzzy_link.as_ref().map(|c| c.index < pos).unwrap_or(true) {
                if link_last < scan_from {
                    link_last = scan_from;
                }
                loop {
                    let m = if link_last <= text.len() { self.fuzzy_link_at(text, link_last) } else { None };
                    let Some((ms, me, g1)) = m else {
                        link_done = true;
                        fuzzy_link = None;
                        break;
                    };
                    link_last = next_pos(ms, me);
                    let c = Cand { schema: String::new(), index: ms + g1, last: me };
                    let ok = c.index >= pos;
                    fuzzy_link = Some(c);
                    if ok {
                        break;
                    }
                    if link_last < scan_from {
                        link_last = scan_from;
                    }
                }
            }
            // Pick the better fuzzy candidate.
            let fuzzy_is_link = match (&fuzzy_mail, &fuzzy_link) {
                (None, Some(_)) => true,
                (Some(m), Some(l)) => l.index < m.index || (l.index == m.index && l.last > m.last),
                _ => false,
            };
            let fuzzy_index = if fuzzy_is_link { fuzzy_link.as_ref().map(|c| c.index) } else { fuzzy_mail.as_ref().map(|c| c.index) };
            let mut schema_cand: Option<Cand> = None;
            if !schema_done {
                loop {
                    if schema_prefix.is_none() {
                        if schema_last < scan_from {
                            schema_last = scan_from;
                        }
                        let m = if schema_last <= text.len() { self.schema_search(text, schema_last) } else { None };
                        let Some((_, start, end)) = m else {
                            schema_done = true;
                            break;
                        };
                        schema_last = end;
                        schema_prefix = Some(Cand { schema: text[start..end].to_string(), index: start, last: end });
                    }
                    let sp = schema_prefix.as_ref().unwrap();
                    if sp.index < pos {
                        schema_prefix = None;
                        continue;
                    }
                    if let Some(fi) = fuzzy_index {
                        if sp.index > fi {
                            break;
                        }
                    }
                    let p = schema_prefix.take().unwrap();
                    let len = self.test_schema_at(text, &p.schema, p.last);
                    if len > 0 {
                        schema_cand = Some(Cand { schema: p.schema, index: p.index, last: p.last + len });
                        break;
                    }
                }
            }
            // 0 = schema, 1 = mail, 2 = link
            let mut which: Option<u8> = schema_cand.as_ref().map(|_| 0);
            let better = |a: &Cand, b: Option<&Cand>| match b {
                None => true,
                Some(b) => a.index < b.index || (a.index == b.index && a.last > b.last),
            };
            let cur = |w: Option<u8>, s: &Option<Cand>, m: &Option<Cand>, l: &Option<Cand>| -> Option<(usize, usize)> {
                match w {
                    Some(0) => s.as_ref().map(|c| (c.index, c.last)),
                    Some(1) => m.as_ref().map(|c| (c.index, c.last)),
                    Some(2) => l.as_ref().map(|c| (c.index, c.last)),
                    _ => None,
                }
            };
            if let Some(m) = &fuzzy_mail {
                let c = cur(which, &schema_cand, &fuzzy_mail, &fuzzy_link);
                if which.is_none() || better(m, c.map(|(i, l)| Cand { schema: String::new(), index: i, last: l }).as_ref()) {
                    which = Some(1);
                }
            }
            if let Some(l) = &fuzzy_link {
                let c = cur(which, &schema_cand, &fuzzy_mail, &fuzzy_link);
                if which.is_none() || better(l, c.map(|(i, l)| Cand { schema: String::new(), index: i, last: l }).as_ref()) {
                    which = Some(2);
                }
            }
            let cand = match which {
                None => break,
                Some(0) => schema_cand.take().unwrap(),
                Some(1) => fuzzy_mail.take().unwrap(),
                _ => fuzzy_link.take().unwrap(),
            };
            let mut m = Match::new(text, &cand.schema, cand.index, cand.last);
            self.normalize(&mut m);
            pos = cand.last;
            result.push(m);
        }
        result
    }
}

impl Match {
    fn new(text: &str, schema: &str, index: usize, last: usize) -> Match {
        let raw = text[index..last].to_string();
        Match { schema: schema.to_ascii_lowercase(), index, last_index: last, text: raw.clone(), url: raw }
    }
}

/// A fuzzy link needs a `.` followed later by something; skip the expensive
/// regex when no `.` exists.
fn quick_fuzzy_candidate(text: &str) -> bool {
    text.contains('.')
}
