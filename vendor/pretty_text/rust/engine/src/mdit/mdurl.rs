//! Ports of mdurl 2.1.0 (parse/format/encode/decode) and punycode.js 2.3.1.

use super::utils::{is_js_space, js_trim};

#[derive(Default, Debug)]
pub struct Url {
    pub protocol: Option<String>,
    pub slashes: bool,
    pub auth: Option<String>,
    pub port: Option<String>,
    pub hostname: Option<String>,
    pub hash: Option<String>,
    pub search: Option<String>,
    pub pathname: Option<String>,
}

fn non_empty(s: &Option<String>) -> Option<&str> {
    s.as_deref().filter(|x| !x.is_empty())
}

pub fn format(u: &Url) -> String {
    let mut r = String::new();
    if let Some(p) = non_empty(&u.protocol) {
        r.push_str(p);
    }
    if u.slashes {
        r.push_str("//");
    }
    if let Some(a) = non_empty(&u.auth) {
        r.push_str(a);
        r.push('@');
    }
    if let Some(h) = non_empty(&u.hostname) {
        if h.contains(':') {
            r.push('[');
            r.push_str(h);
            r.push(']');
        } else {
            r.push_str(h);
        }
    }
    if let Some(p) = non_empty(&u.port) {
        r.push(':');
        r.push_str(p);
    }
    for part in [&u.pathname, &u.search, &u.hash] {
        if let Some(p) = non_empty(part) {
            r.push_str(p);
        }
    }
    r
}

const NON_HOST_CHARS: &[char] = &['%', '/', '?', ';', '#', '\'', '{', '}', '|', '\\', '^', '`', '<', '>', '"', ' ', '\r', '\n', '\t'];

fn slashed_protocol(p: &str) -> bool {
    matches!(p, "http" | "https" | "ftp" | "gopher" | "file" | "http:" | "https:" | "ftp:" | "gopher:" | "file:")
}

fn hostless_protocol(p: &str) -> bool {
    p == "javascript" || p == "javascript:"
}

fn is_host_part_char(c: char) -> bool {
    c == '+' || c == '_' || c == '-' || c.is_ascii_alphanumeric()
}

fn host_part_ok(part: &str) -> bool {
    part.chars().count() <= 63 && part.chars().all(is_host_part_char)
}

/// `urlParse(url, slashesDenoteHost = true)` as markdown-it calls it.
pub fn parse(url: &str) -> Url {
    let mut u = Url::default();
    let mut rest: String = js_trim(url).to_string();

    // protocolPattern = /^([a-z0-9.+-]+:)/i
    let pb = rest.as_bytes();
    let mut i = 0;
    while i < pb.len() && (pb[i].is_ascii_alphanumeric() || matches!(pb[i], b'.' | b'+' | b'-')) {
        i += 1;
    }
    let mut proto: Option<String> = None;
    let mut lower_proto = String::new();
    if i > 0 && i < pb.len() && pb[i] == b':' {
        let p = rest[..=i].to_string();
        lower_proto = p.to_ascii_lowercase();
        rest = rest[i + 1..].to_string();
        u.protocol = Some(p.clone());
        proto = Some(p);
    }

    let mut slashes = false;
    // slashesDenoteHost is always true here.
    slashes = rest.starts_with("//") || slashes;
    if slashes && !proto.as_deref().map(hostless_protocol).unwrap_or(false) {
        rest = rest[2..].to_string();
        u.slashes = true;
    }

    let proto_hostless = proto.as_deref().map(hostless_protocol).unwrap_or(false);
    let proto_slashed = proto.as_deref().map(slashed_protocol).unwrap_or(false);
    if !proto_hostless && (slashes || (proto.is_some() && !proto_slashed)) {
        let mut host_end: Option<usize> = None;
        for c in ['/', '?', '#'] {
            if let Some(h) = rest.find(c) {
                if host_end.map(|e| h < e).unwrap_or(true) {
                    host_end = Some(h);
                }
            }
        }
        let at_sign = match host_end {
            None => rest.rfind('@'),
            Some(e) => rest[..(e + 1).min(rest.len())].rfind('@'),
        };
        if let Some(a) = at_sign {
            u.auth = Some(rest[..a].to_string());
            rest = rest[a + 1..].to_string();
        }
        let mut host_end: Option<usize> = None;
        for &c in NON_HOST_CHARS {
            if let Some(h) = rest.find(c) {
                if host_end.map(|e| h < e).unwrap_or(true) {
                    host_end = Some(h);
                }
            }
        }
        let mut host_end = host_end.unwrap_or(rest.len());
        if host_end > 0 && rest.as_bytes()[host_end - 1] == b':' {
            host_end -= 1;
        }
        let host = rest[..host_end].to_string();
        rest = rest[host_end..].to_string();
        // parseHost: portPattern = /:[0-9]*$/
        let mut h = host.as_str();
        let hb = h.as_bytes();
        let mut j = hb.len();
        while j > 0 && hb[j - 1].is_ascii_digit() {
            j -= 1;
        }
        if j > 0 && hb[j - 1] == b':' {
            let port = &h[j..];
            if !port.is_empty() {
                u.port = Some(port.to_string());
            }
            h = &h[..j - 1];
        }
        let mut hostname = h.to_string();
        let ipv6 = hostname.starts_with('[') && hostname.ends_with(']');
        if !ipv6 {
            let parts: Vec<String> = hostname.split('.').map(|s| s.to_string()).collect();
            for (idx, part) in parts.iter().enumerate() {
                if part.is_empty() {
                    continue;
                }
                if !host_part_ok(part) {
                    let newpart: String = part.chars().map(|c| if (c as u32) > 127 { 'x' } else { c }).collect();
                    if !host_part_ok(&newpart) {
                        let mut valid: Vec<String> = parts[..idx].to_vec();
                        let mut not_host: Vec<String> = parts[idx + 1..].to_vec();
                        // hostnamePartStart = /^([+a-z0-9A-Z_-]{0,63})(.*)$/ ; `.` excludes line terminators
                        let mut k = 0;
                        let mut n = 0;
                        for (bi, c) in part.char_indices() {
                            if n < 63 && is_host_part_char(c) {
                                k = bi + c.len_utf8();
                                n += 1;
                            } else {
                                break;
                            }
                        }
                        let tail = &part[k..];
                        if !tail.contains(['\n', '\r', '\u{2028}', '\u{2029}']) {
                            valid.push(part[..k].to_string());
                            not_host.insert(0, tail.to_string());
                        }
                        if !not_host.is_empty() {
                            rest = not_host.join(".") + &rest;
                        }
                        hostname = valid.join(".");
                        break;
                    }
                }
            }
        }
        if hostname.encode_utf16().count() > 255 {
            hostname = String::new();
        }
        if ipv6 && !hostname.is_empty() {
            hostname = hostname[1..hostname.len() - 1].to_string();
        }
        u.hostname = Some(hostname);
    }

    if let Some(hash) = rest.find('#') {
        u.hash = Some(rest[hash..].to_string());
        rest.truncate(hash);
    }
    if let Some(qm) = rest.find('?') {
        u.search = Some(rest[qm..].to_string());
        rest.truncate(qm);
    }
    if !rest.is_empty() {
        u.pathname = Some(rest);
    }
    if slashed_protocol(&lower_proto) && u.hostname.as_deref().map(|h| !h.is_empty()).unwrap_or(false) && u.pathname.is_none() {
        u.pathname = Some(String::new());
    }
    let _ = is_js_space;
    u
}

const HEX: &[u8; 16] = b"0123456789ABCDEF";

fn push_pct(out: &mut String, b: u8) {
    out.push('%');
    out.push(HEX[(b >> 4) as usize] as char);
    out.push(HEX[(b & 15) as usize] as char);
}

/// `encode(str)` with the default exclude set and keepEscaped.
pub fn encode(s: &str) -> String {
    const EXCLUDE: &[u8] = b";/?:@&=+$,-_.!~*'()#";
    let b = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if c == b'%' && i + 2 < b.len() && b[i + 1].is_ascii_hexdigit() && b[i + 2].is_ascii_hexdigit() {
            out.push_str(&s[i..i + 3]);
            i += 3;
            continue;
        }
        if c < 128 {
            if c.is_ascii_alphanumeric() || EXCLUDE.contains(&c) {
                out.push(c as char);
            } else {
                push_pct(&mut out, c);
            }
            i += 1;
            continue;
        }
        // encodeURIComponent of one character: its UTF-8 bytes.
        let ch = s[i..].chars().next().unwrap();
        let l = ch.len_utf8();
        for &bb in &b[i..i + l] {
            push_pct(&mut out, bb);
        }
        i += l;
    }
    out
}

fn hexval(c: u8) -> u32 {
    (c as char).to_digit(16).unwrap()
}

/// `decode(str, exclude)`
pub fn decode(s: &str, exclude: &str) -> String {
    if !s.contains('%') {
        return s.to_string();
    }
    let b = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    let is_seq = |p: usize| p + 2 < b.len() && b[p] == b'%' && b[p + 1].is_ascii_hexdigit() && b[p + 2].is_ascii_hexdigit();
    while i < b.len() {
        if !is_seq(i) {
            let ch = s[i..].chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
            continue;
        }
        // Collect the run of %XX sequences.
        let start = i;
        let mut end = i;
        while is_seq(end) {
            end += 3;
        }
        let bytes: Vec<u32> = (start..end).step_by(3).map(|p| hexval(b[p + 1]) * 16 + hexval(b[p + 2])).collect();
        let raw = |k: usize| &s[start + k * 3..start + k * 3 + 3];
        let l = bytes.len();
        let mut k = 0;
        while k < l {
            let b1 = bytes[k];
            if b1 < 128 {
                let ch = b1 as u8 as char;
                if exclude.contains(ch) {
                    out.push_str(&format!("%{:02X}", b1));
                } else {
                    out.push(ch);
                }
                let _ = raw;
                k += 1;
                continue;
            }
            if (b1 & 0xE0) == 0xC0 && k + 1 < l {
                let b2 = bytes[k + 1];
                if (b2 & 0xC0) == 0x80 {
                    let chr = ((b1 << 6) & 0x7C0) | (b2 & 0x3F);
                    if chr < 0x80 {
                        out.push_str("\u{fffd}\u{fffd}");
                    } else {
                        out.push(char::from_u32(chr).unwrap_or('\u{fffd}'));
                    }
                    k += 2;
                    continue;
                }
            }
            if (b1 & 0xF0) == 0xE0 && k + 2 < l {
                let (b2, b3) = (bytes[k + 1], bytes[k + 2]);
                if (b2 & 0xC0) == 0x80 && (b3 & 0xC0) == 0x80 {
                    let chr = ((b1 << 12) & 0xF000) | ((b2 << 6) & 0xFC0) | (b3 & 0x3F);
                    if chr < 0x800 || (0xD800..=0xDFFF).contains(&chr) {
                        out.push_str("\u{fffd}\u{fffd}\u{fffd}");
                    } else {
                        out.push(char::from_u32(chr).unwrap_or('\u{fffd}'));
                    }
                    k += 3;
                    continue;
                }
            }
            if (b1 & 0xF8) == 0xF0 && k + 3 < l {
                let (b2, b3, b4) = (bytes[k + 1], bytes[k + 2], bytes[k + 3]);
                if (b2 & 0xC0) == 0x80 && (b3 & 0xC0) == 0x80 && (b4 & 0xC0) == 0x80 {
                    let chr = ((b1 << 18) & 0x1C0000) | ((b2 << 12) & 0x3F000) | ((b3 << 6) & 0xFC0) | (b4 & 0x3F);
                    if !(0x10000..=0x10FFFF).contains(&chr) {
                        out.push_str("\u{fffd}\u{fffd}\u{fffd}\u{fffd}");
                    } else {
                        out.push(char::from_u32(chr).unwrap());
                    }
                    k += 4;
                    continue;
                }
            }
            out.push('\u{fffd}');
            k += 1;
        }
        i = end;
    }
    out
}

// ------------------------------------------------------------ punycode

const BASE: u32 = 36;
const T_MIN: u32 = 1;
const T_MAX: u32 = 26;
const SKEW: u32 = 38;
const DAMP: u32 = 700;
const MAX_INT: u32 = 2147483647;

fn adapt(mut delta: u32, num_points: u32, first: bool) -> u32 {
    let mut k = 0;
    delta = if first { delta / DAMP } else { delta >> 1 };
    delta += delta / num_points;
    while delta > 455 {
        delta /= BASE - T_MIN;
        k += BASE;
    }
    k + 36 * delta / (delta + SKEW)
}

fn digit_to_basic(d: u32) -> char {
    (d + 22 + if d < 26 { 75 } else { 0 }) as u8 as char
}

fn puny_encode(input: &str) -> Option<String> {
    let input: Vec<u32> = input.chars().map(|c| c as u32).collect();
    let mut out = String::new();
    let (mut n, mut delta, mut bias) = (128u32, 0u32, 72u32);
    for &c in &input {
        if c < 128 {
            out.push(c as u8 as char);
        }
    }
    let basic = out.len() as u32;
    let mut handled = basic;
    if basic > 0 {
        out.push('-');
    }
    while (handled as usize) < input.len() {
        let mut m = MAX_INT;
        for &c in &input {
            if c >= n && c < m {
                m = c;
            }
        }
        let hp1 = handled + 1;
        if m - n > (MAX_INT - delta) / hp1 {
            return None;
        }
        delta += (m - n) * hp1;
        n = m;
        for &c in &input {
            if c < n {
                delta += 1;
                if delta > MAX_INT {
                    return None;
                }
            }
            if c == n {
                let mut q = delta;
                let mut k = BASE;
                loop {
                    let t = if k <= bias {
                        T_MIN
                    } else if k >= bias + T_MAX {
                        T_MAX
                    } else {
                        k - bias
                    };
                    if q < t {
                        break;
                    }
                    out.push(digit_to_basic(t + (q - t) % (BASE - t)));
                    q = (q - t) / (BASE - t);
                    k += BASE;
                }
                out.push(digit_to_basic(q));
                bias = adapt(delta, hp1, handled == basic);
                delta = 0;
                handled += 1;
            }
        }
        delta += 1;
        n += 1;
    }
    Some(out)
}

fn basic_to_digit(c: u32) -> u32 {
    match c {
        48..=57 => 26 + (c - 48),
        65..=90 => c - 65,
        97..=122 => c - 97,
        _ => BASE,
    }
}

fn puny_decode(input: &str) -> Option<String> {
    let inp: Vec<u32> = input.encode_utf16().map(|c| c as u32).collect();
    let mut output: Vec<u32> = Vec::new();
    let (mut i, mut n, mut bias) = (0u32, 128u32, 72u32);
    let basic = inp.iter().rposition(|&c| c == '-' as u32).unwrap_or(0);
    for &c in &inp[..basic] {
        if c >= 128 {
            return None;
        }
        output.push(c);
    }
    let mut index = if basic > 0 { basic + 1 } else { 0 };
    while index < inp.len() {
        let oldi = i;
        let mut w = 1u32;
        let mut k = BASE;
        loop {
            if index >= inp.len() {
                return None;
            }
            let digit = basic_to_digit(inp[index]);
            index += 1;
            if digit >= BASE {
                return None;
            }
            if digit > (MAX_INT - i) / w {
                return None;
            }
            i += digit * w;
            let t = if k <= bias {
                T_MIN
            } else if k >= bias + T_MAX {
                T_MAX
            } else {
                k - bias
            };
            if digit < t {
                break;
            }
            if w > MAX_INT / (BASE - t) {
                return None;
            }
            w *= BASE - t;
            k += BASE;
        }
        let out = output.len() as u32 + 1;
        bias = adapt(i - oldi, out, oldi == 0);
        if i / out > MAX_INT - n {
            return None;
        }
        n += i / out;
        i %= out;
        output.insert(i as usize, n);
        i += 1;
    }
    let mut s = String::new();
    for c in output {
        s.push(char::from_u32(c)?);
    }
    Some(s)
}

fn map_domain(domain: &str, f: &dyn Fn(&str) -> Option<String>) -> Option<String> {
    let parts: Vec<&str> = domain.split('@').collect();
    let (prefix, dom) = if parts.len() > 1 { (format!("{}@", parts[0]), parts[1]) } else { (String::new(), domain) };
    let dom = dom.replace(['\u{3002}', '\u{FF0E}', '\u{FF61}'], ".");
    let mut labels = Vec::new();
    for l in dom.split('.') {
        labels.push(f(l)?);
    }
    Some(prefix + &labels.join("."))
}

pub fn to_ascii(s: &str) -> Option<String> {
    map_domain(s, &|l| if l.is_ascii() { Some(l.to_string()) } else { puny_encode(l).map(|e| format!("xn--{e}")) })
}

pub fn to_unicode(s: &str) -> Option<String> {
    map_domain(s, &|l| if l.starts_with("xn--") { puny_decode(&l[4..].to_lowercase()) } else { Some(l.to_string()) })
}
