//! The parts of moment 2.31 and moment-timezone 0.6 that discourse-local-dates uses, with the
//! `en` locale and a UTC process time zone.

use super::tzdata::{NAMES, PACKED};
use pretty_text_engine::mdit::utils::is_js_space;

const MS_PER_DAY: f64 = 86_400_000.0;

// ------------------------------------------------------------ calendar

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

fn is_leap(y: i64) -> bool {
    (y % 4 == 0 && y % 100 != 0) || y % 400 == 0
}

fn days_in_month(y: i64, m0: i64) -> i64 {
    if !(0..12).contains(&m0) {
        return 0;
    }
    [31, if is_leap(y) { 29 } else { 28 }, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31][m0 as usize]
}

/// `Date.UTC` for in-range fields.
fn utc_ms(y: i64, m0: i64, d: i64, h: i64, mi: i64, s: i64, ms: i64) -> f64 {
    let days = days_from_civil(y, m0 + 1, d);
    (days as f64) * MS_PER_DAY + ((h * 3600 + mi * 60 + s) * 1000 + ms) as f64
}

struct Fields {
    year: i64,
    month: i64,
    date: i64,
    day: i64,
    hour: i64,
    minute: i64,
    second: i64,
    ms: i64,
}

fn fields(local_ms: f64) -> Fields {
    let t = local_ms as i64;
    let days = t.div_euclid(86_400_000);
    let rem = t.rem_euclid(86_400_000);
    let (y, m, d) = civil_from_days(days);
    Fields {
        year: y,
        month: m - 1,
        date: d,
        day: (days + 4).rem_euclid(7),
        hour: rem / 3_600_000,
        minute: rem / 60_000 % 60,
        second: rem / 1000 % 60,
        ms: rem % 1000,
    }
}

// ------------------------------------------------------------ zones

pub struct Zone {
    abbrs: Vec<String>,
    offsets: Vec<f64>,
    untils: Vec<f64>,
}

fn base60_digit(c: u8) -> f64 {
    (match c {
        b'0'..=b'9' => c - b'0',
        b'a'..=b'z' => c - b'a' + 10,
        _ => c - b'A' + 36,
    }) as f64
}

fn unpack_base60(s: &str) -> f64 {
    let (sign, s) = match s.strip_prefix('-') {
        Some(r) => (-1.0, r),
        None => (1.0, s),
    };
    let (whole, frac) = s.split_once('.').unwrap_or((s, ""));
    let mut out = 0.0;
    for c in whole.bytes() {
        out = 60.0 * out + base60_digit(c);
    }
    let mut mul = 1.0;
    for c in frac.bytes() {
        mul /= 60.0;
        out += base60_digit(c) * mul;
    }
    out * sign
}

fn unpack(packed: &str) -> Zone {
    let data: Vec<&str> = packed.split('|').collect();
    let abbrs: Vec<&str> = data[1].split(' ').collect();
    let offsets: Vec<f64> = data[2].split(' ').map(unpack_base60).collect();
    let indices: Vec<usize> = data[3].bytes().map(|c| base60_digit(c) as usize).collect();
    let raw: Vec<f64> = data[4].split(' ').map(unpack_base60).collect();
    let mut untils = Vec::with_capacity(indices.len());
    for i in 0..indices.len() {
        let prev = if i == 0 { 0.0 } else { untils[i - 1] };
        untils.push((prev + raw.get(i).copied().unwrap_or(f64::NAN) * 60000.0).round());
    }
    if let Some(l) = untils.last_mut() {
        *l = f64::INFINITY;
    }
    Zone { abbrs: indices.iter().map(|&i| abbrs[i].to_string()).collect(), offsets: indices.iter().map(|&i| offsets[i]).collect(), untils }
}

fn normalize_name(name: &str) -> String {
    name.to_lowercase().replace('/', "_")
}

fn entry(name: &str) -> Option<&'static (&'static str, &'static str, u16, bool)> {
    let n = normalize_name(name);
    NAMES.binary_search_by(|e| e.0.cmp(n.as_str())).ok().map(|i| &NAMES[i])
}

/// Whether `moment.tz.names()` includes `name`.
pub fn is_listed(name: &str) -> bool {
    entry(name).is_some_and(|e| e.1 == name && e.3)
}

thread_local! {
    static ZONES: std::cell::RefCell<std::collections::BTreeMap<u16, std::rc::Rc<Zone>>> = Default::default();
}

/// `moment.tz.zone(name)`, unpacked once per zone.
pub fn zone(name: &str) -> Option<std::rc::Rc<Zone>> {
    let i = entry(name)?.2;
    Some(ZONES.with(|z| z.borrow_mut().entry(i).or_insert_with(|| std::rc::Rc::new(unpack(PACKED[i as usize]))).clone()))
}

impl Zone {
    fn index(&self, t: f64) -> Option<usize> {
        let u = &self.untils;
        let len = u.len();
        if t < u[0] {
            return Some(0);
        }
        if len > 1 && u[len - 1] == f64::INFINITY && t >= u[len - 2] {
            return Some(len - 1);
        }
        if t >= u[len - 1] {
            return None;
        }
        let (mut lo, mut hi) = (0, len - 1);
        while hi - lo > 1 {
            let mid = (lo + hi) / 2;
            if u[mid] <= t {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        Some(hi)
    }

    fn utc_offset(&self, t: f64) -> f64 {
        self.index(t).map(|i| self.offsets[i]).unwrap_or(f64::NAN)
    }

    fn abbr(&self, t: f64) -> String {
        self.index(t).map(|i| self.abbrs[i].clone()).unwrap_or_else(|| "undefined".into())
    }

    /// `zone.parse`, with `moveInvalidForward` on and `moveAmbiguousForward` off.
    fn parse(&self, t: f64) -> f64 {
        let max = self.untils.len() - 1;
        for i in 0..max {
            let mut offset = self.offsets[i];
            let next = self.offsets[i + 1];
            if offset > next {
                offset = next;
            }
            if t < self.untils[i] - offset * 60000.0 {
                return self.offsets[i];
            }
        }
        self.offsets[max]
    }
}

// ------------------------------------------------------------ moments

/// A moment: an instant, the offset it displays in, and its zone.
pub struct Moment {
    valid: bool,
    instant: f64,
    offset: f64,
    is_utc: bool,
    zone: Option<std::rc::Rc<Zone>>,
}

fn to_int(s: &str) -> i64 {
    s.parse::<f64>().ok().filter(|v| v.is_finite()).map(|v| v.trunc() as i64).unwrap_or(0)
}

fn digits_at(s: &[u8], at: usize, min: usize, max: usize) -> Option<(usize, usize)> {
    for start in at..s.len() {
        let n = s[start..].iter().take(max).take_while(|c| c.is_ascii_digit()).count();
        if n >= min {
            return Some((start, start + n));
        }
    }
    None
}

#[derive(Default)]
struct Parts {
    year: Option<i64>,
    month: Option<i64>,
    date: Option<i64>,
    hour: i64,
    minute: i64,
    second: i64,
    ms: i64,
}

/// `configFromArray` and `checkOverflow`; returns the UTC timestamp of the wall time.
fn from_parts(p: &Parts) -> Option<f64> {
    let (y, m, d) = (p.year?, p.month.unwrap_or(0), p.date.unwrap_or(1));
    let overflow = !(0..=11).contains(&m)
        || d < 1
        || d > days_in_month(y, m)
        || !(0..=24).contains(&p.hour)
        || (p.hour == 24 && (p.minute != 0 || p.second != 0 || p.ms != 0))
        || !(0..=59).contains(&p.minute)
        || !(0..=59).contains(&p.second)
        || !(0..=999).contains(&p.ms);
    if overflow {
        return None;
    }
    let t = utc_ms(y, m, d, 0, p.minute, p.second, p.ms) + (p.hour as f64) * 3_600_000.0;
    (t.abs() <= 8.64e15).then_some(t)
}

/// `moment(s, "YYYY-M-D")`, not strict, formatted back as `YYYY-MM-DD`.
pub fn normalize_date(s: &str) -> String {
    let b = s.as_bytes();
    let mut p = Parts::default();
    let mut at = 0;
    let mut any = false;
    for (i, token) in ["YYYY", "-", "M", "-", "D"].iter().enumerate() {
        if *token == "-" {
            if let Some(off) = s[at..].find('-') {
                at += off + 1;
            }
            continue;
        }
        let max = if i == 0 { 4 } else { 2 };
        let Some((start, end)) = digits_at(b, at, 1, max) else { continue };
        let input = &s[start..end];
        at = end;
        any = true;
        match *token {
            "YYYY" => p.year = Some(if input.len() == 2 { to_int(input) + if to_int(input) > 68 { 1900 } else { 2000 } } else { to_int(input) }),
            "M" => p.month = Some(to_int(input) - 1),
            _ => p.date = Some(to_int(input)),
        }
    }
    if !any || p.year.is_none() {
        return "Invalid date".into();
    }
    match from_parts(&p) {
        Some(t) => {
            let f = fields(t);
            format!("{}-{}-{}", zero_fill(f.year, 4, false), zero_fill(f.month + 1, 2, false), zero_fill(f.date, 2, false))
        }
        None => "Invalid date".into(),
    }
}

/// moment's `extendedIsoRegex` for a `YYYY-MM-DD` date with an optional `T` time and offset.
/// Returns the wall-time timestamp and the offset in minutes, when one is given.
fn parse_iso(s: &str) -> Option<(f64, Option<f64>)> {
    let s = s.trim_start_matches(|c: char| is_js_space(c));
    let b = s.as_bytes();
    let digit = |i: usize| b.get(i).is_some_and(|c| c.is_ascii_digit());
    if !(b.len() >= 10 && (0..4).all(digit) && b[4] == b'-' && digit(5) && digit(6) && b[7] == b'-' && digit(8) && digit(9)) {
        return None;
    }
    let mut p = Parts { year: Some(to_int(&s[0..4])), month: Some(to_int(&s[5..7]) - 1), date: Some(to_int(&s[8..10])), ..Default::default() };
    let mut tzm = None;
    let mut i = 10;
    if i < b.len() {
        if b[i] != b'T' && b[i] != b' ' {
            return None;
        }
        i += 1;
        let two = |i: usize| digit(i) && digit(i + 1);
        if !two(i) {
            return None;
        }
        p.hour = to_int(&s[i..i + 2]);
        i += 2;
        if b.get(i) == Some(&b':') && two(i + 1) {
            p.minute = to_int(&s[i + 1..i + 3]);
            i += 3;
            if b.get(i) == Some(&b':') && two(i + 1) {
                p.second = to_int(&s[i + 1..i + 3]);
                i += 3;
                if matches!(b.get(i), Some(b'.') | Some(b',')) && digit(i + 1) {
                    let n = b[i + 1..].iter().take_while(|c| c.is_ascii_digit()).count();
                    let frac: f64 = format!("0.{}", &s[i + 1..i + 1 + n]).parse().unwrap_or(0.0);
                    p.ms = (frac * 1000.0).trunc() as i64;
                    i += 1 + n;
                }
            }
        }
        let rest = &s[i..];
        if !rest.is_empty() {
            let r = rest.as_bytes();
            if (r[0] == b'+' || r[0] == b'-') && r.len() >= 3 && r[1].is_ascii_digit() && r[2].is_ascii_digit() {
                let mut j = 3;
                let mut minutes = 0;
                if r.get(j) == Some(&b':') {
                    j += 1;
                }
                if r.len() >= j + 2 && r[j].is_ascii_digit() && r[j + 1].is_ascii_digit() {
                    minutes = to_int(&rest[j..j + 2]);
                    j += 2;
                } else if r.get(3) == Some(&b':') {
                    return None;
                }
                if j != r.len() {
                    return None;
                }
                let m = (to_int(&rest[1..3]) * 60 + minutes) as f64;
                tzm = Some(if r[0] == b'+' { m } else { -m });
            } else if rest.trim_start_matches(|c: char| is_js_space(c)) == "Z" {
                tzm = Some(0.0);
            } else {
                return None;
            }
        }
    }
    Some((from_parts(&p)?, tzm))
}

impl Moment {
    fn invalid() -> Moment {
        Moment { valid: false, instant: f64::NAN, offset: 0.0, is_utc: true, zone: None }
    }

    /// `moment.tz(input, name)` for a string input.
    pub fn tz_parse(input: &str, name: &str) -> Moment {
        let Some((wall, tzm)) = parse_iso(input) else { return Moment::invalid() };
        let zone = zone(name);
        let instant = match (tzm, &zone) {
            (Some(m), _) => wall - m * 60000.0,
            (None, Some(z)) => (wall + z.parse(wall) * 60000.0).trunc(),
            (None, None) => wall,
        };
        let mut m = Moment { valid: true, instant, offset: 0.0, is_utc: true, zone: None };
        m.tz(name);
        m
    }

    pub fn utc(&mut self) -> &mut Self {
        self.zone = None;
        self.offset = 0.0;
        self.is_utc = true;
        self
    }

    pub fn tz(&mut self, name: &str) -> &mut Self {
        if let Some(z) = zone(name) {
            let mut off = z.utc_offset(self.instant);
            if off.abs() < 16.0 {
                off /= 60.0;
            }
            let mut input = -off;
            if input.abs() < 16.0 {
                input *= 60.0;
            }
            self.offset = input;
            self.is_utc = true;
            self.zone = Some(z);
        }
        self
    }

    pub fn format(&self, format: Option<&str>) -> String {
        if !self.valid || self.instant.is_nan() {
            return "Invalid date".into();
        }
        let f = match format {
            Some(f) if !f.is_empty() => f.to_string(),
            _ => if self.is_utc && self.zone.is_none() { "YYYY-MM-DDTHH:mm:ss[Z]" } else { "YYYY-MM-DDTHH:mm:ssZ" }.to_string(),
        };
        let local = (self.instant + self.offset * 60000.0).trunc();
        let fl = fields(local);
        let mut out = String::new();
        for tok in tokenize(&expand_format(&f)) {
            match self.token(&tok, &fl, local) {
                Some(s) => out.push_str(&s),
                None => out.push_str(&remove_formatting(&tok)),
            }
        }
        out
    }

    fn token(&self, tok: &str, f: &Fields, local: f64) -> Option<String> {
        let zf = |n: i64, w: usize| zero_fill(n, w, false);
        let h12 = if f.hour % 12 == 0 { 12 } else { f.hour % 12 };
        let doy = day_of_year(f);
        let (week, week_year) = week_of_year(f, doy, 0, 6);
        let (iso_week, iso_year) = week_of_year(f, doy, 1, 4);
        let era_year = if f.year >= 1 { f.year } else { 1 - f.year };
        let ms = f.ms;
        Some(match tok {
            "Y" => {
                if f.year <= 9999 {
                    zf(f.year, 4)
                } else {
                    format!("+{}", f.year)
                }
            }
            "YY" => zf(f.year % 100, 2),
            "YYYY" => zf(f.year, 4),
            "YYYYY" => zf(f.year, 5),
            "YYYYYY" => zero_fill(f.year, 6, true),
            "M" => (f.month + 1).to_string(),
            "MM" => zf(f.month + 1, 2),
            "Mo" => ordinal(f.month + 1),
            "MMM" => MONTHS[f.month as usize][..3].to_string(),
            "MMMM" => MONTHS[f.month as usize].to_string(),
            "D" => f.date.to_string(),
            "DD" => zf(f.date, 2),
            "Do" => ordinal(f.date),
            "DDD" => doy.to_string(),
            "DDDD" => zf(doy, 3),
            "DDDo" => ordinal(doy),
            "d" | "e" => f.day.to_string(),
            "do" => ordinal(f.day),
            "dd" => WEEKDAYS[f.day as usize][..2].to_string(),
            "ddd" => WEEKDAYS[f.day as usize][..3].to_string(),
            "dddd" => WEEKDAYS[f.day as usize].to_string(),
            "E" => (if f.day == 0 { 7 } else { f.day }).to_string(),
            "eHHmm" => format!("{}{}{}", f.day, zf(f.hour, 2), zf(f.minute, 2)),
            "w" => week.to_string(),
            "ww" => zf(week, 2),
            "wo" => ordinal(week),
            "W" => iso_week.to_string(),
            "WW" => zf(iso_week, 2),
            "Wo" => ordinal(iso_week),
            "gg" => zf(week_year % 100, 2),
            "gggg" => zf(week_year, 4),
            "ggggg" => zf(week_year, 5),
            "GG" => zf(iso_year % 100, 2),
            "GGGG" => zf(iso_year, 4),
            "GGGGG" => zf(iso_year, 5),
            "Q" => ((f.month + 3) / 3).to_string(),
            "Qo" => ordinal((f.month + 3) / 3),
            "H" => f.hour.to_string(),
            "HH" => zf(f.hour, 2),
            "h" => h12.to_string(),
            "hh" => zf(h12, 2),
            "k" => (if f.hour == 0 { 24 } else { f.hour }).to_string(),
            "kk" => zf(if f.hour == 0 { 24 } else { f.hour }, 2),
            "hmm" => format!("{h12}{}", zf(f.minute, 2)),
            "hmmss" => format!("{h12}{}{}", zf(f.minute, 2), zf(f.second, 2)),
            "Hmm" => format!("{}{}", f.hour, zf(f.minute, 2)),
            "Hmmss" => format!("{}{}{}", f.hour, zf(f.minute, 2), zf(f.second, 2)),
            "a" => (if f.hour > 11 { "pm" } else { "am" }).to_string(),
            "A" => (if f.hour > 11 { "PM" } else { "AM" }).to_string(),
            "m" => f.minute.to_string(),
            "mm" => zf(f.minute, 2),
            "s" => f.second.to_string(),
            "ss" => zf(f.second, 2),
            "S" => (ms / 100).to_string(),
            "SS" => zf(ms / 10, 2),
            "SSS" => zf(ms, 3),
            "SSSS" => zf(ms * 10, 4),
            "SSSSS" => zf(ms * 100, 5),
            "SSSSSS" => zf(ms * 1000, 6),
            "SSSSSSS" => zf(ms * 10_000, 7),
            "SSSSSSSS" => zf(ms * 100_000, 8),
            "SSSSSSSSS" => zf(ms * 1_000_000, 9),
            "Z" | "ZZ" => {
                let (sign, o) = if self.offset < 0.0 { ('-', -self.offset) } else { ('+', self.offset) };
                let sep = if tok == "Z" { ":" } else { "" };
                format!("{sign}{}{sep}{}", zf((o / 60.0).trunc() as i64, 2), zf((o.trunc() as i64) % 60, 2))
            }
            "z" | "zz" => match &self.zone {
                Some(z) => z.abbr(self.instant),
                None if tok == "z" => (if self.is_utc { "UTC" } else { "" }).to_string(),
                None => (if self.is_utc { "Coordinated Universal Time" } else { "" }).to_string(),
            },
            "X" => (self.instant / 1000.0).floor().to_string(),
            "x" => format!("{}", self.instant as i64),
            "N" | "NN" | "NNN" | "NNNNN" => (if f.year >= 1 { "AD" } else { "BC" }).to_string(),
            "NNNN" => (if f.year >= 1 { "Anno Domini" } else { "Before Christ" }).to_string(),
            "y" => era_year.to_string(),
            "yo" => ordinal(era_year),
            "yy" => zf(era_year, 2),
            "yyy" => zf(era_year, 3),
            "yyyy" => zf(era_year, 4),
            _ => {
                let _ = local;
                return None;
            }
        })
    }
}

const MONTHS: [&str; 12] = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
const WEEKDAYS: [&str; 7] = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];

fn zero_fill(n: i64, width: usize, force_sign: bool) -> String {
    let abs = n.unsigned_abs().to_string();
    let sign = if n >= 0 { if force_sign { "+" } else { "" } } else { "-" };
    format!("{sign}{}{abs}", "0".repeat(width.saturating_sub(abs.len())))
}

fn ordinal(n: i64) -> String {
    let b = n % 10;
    let suffix = if (n % 100) / 10 == 1 {
        "th"
    } else {
        match b {
            1 => "st",
            2 => "nd",
            3 => "rd",
            _ => "th",
        }
    };
    format!("{n}{suffix}")
}

fn day_of_year(f: &Fields) -> i64 {
    days_from_civil(f.year, f.month + 1, f.date) - days_from_civil(f.year, 1, 1) + 1
}

fn first_week_offset(year: i64, dow: i64, doy: i64) -> i64 {
    let fwd = 7 + dow - doy;
    let weekday = (days_from_civil(year, 1, fwd) + 4).rem_euclid(7);
    let fwdlw = (7 + weekday - dow) % 7;
    -fwdlw + fwd - 1
}

fn weeks_in_year(year: i64, dow: i64, doy: i64) -> i64 {
    let days = if is_leap(year) { 366 } else { 365 };
    (days - first_week_offset(year, dow, doy) + first_week_offset(year + 1, dow, doy)) / 7
}

fn week_of_year(f: &Fields, day_of_year: i64, dow: i64, doy: i64) -> (i64, i64) {
    let week = (day_of_year - first_week_offset(f.year, dow, doy) - 1).div_euclid(7) + 1;
    if week < 1 {
        (week + weeks_in_year(f.year - 1, dow, doy), f.year - 1)
    } else if week > weeks_in_year(f.year, dow, doy) {
        (week - weeks_in_year(f.year, dow, doy), f.year + 1)
    } else {
        (week, f.year)
    }
}

const LONG_FORMATS: &[(&str, &str)] = &[
    ("LTS", "h:mm:ss A"),
    ("LT", "h:mm A"),
    ("L", "MM/DD/YYYY"),
    ("LL", "MMMM D, YYYY"),
    ("LLL", "MMMM D, YYYY h:mm A"),
    ("LLLL", "dddd, MMMM D, YYYY h:mm A"),
    ("l", "M/D/YYYY"),
    ("ll", "MMM D, YYYY"),
    ("lll", "MMM D, YYYY h:mm A"),
    ("llll", "ddd, MMM D, YYYY h:mm A"),
];

/// Splits on `localFormattingTokens`: `(\[[^\[]*\])|(\\)?(LTS|LT|LL?L?L?|l{1,4})`.
fn local_tokens(s: &str) -> Vec<(usize, usize)> {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if let Some(e) = bracket_end(s, i) {
            out.push((i, e));
            i = e;
            continue;
        }
        let start = i;
        let mut j = i;
        if b[j] == b'\\' {
            j += 1;
        }
        let rest = &s[j..];
        let len = if rest.starts_with("LTS") {
            3
        } else if rest.starts_with("LT") {
            2
        } else if rest.starts_with('L') {
            1 + rest[1..].bytes().take(3).take_while(|&c| c == b'L').count()
        } else if rest.starts_with('l') {
            rest.bytes().take(4).take_while(|&c| c == b'l').count()
        } else {
            0
        };
        if len > 0 {
            out.push((start, j + len));
            i = j + len;
        } else {
            i += s[i..].chars().next().map_or(1, char::len_utf8);
        }
    }
    out
}

fn expand_format(format: &str) -> String {
    let mut f = format.to_string();
    for _ in 0..6 {
        let toks = local_tokens(&f);
        if toks.is_empty() {
            break;
        }
        let mut out = String::new();
        let mut last = 0;
        for (s, e) in toks {
            out.push_str(&f[last..s]);
            let t = &f[s..e];
            out.push_str(LONG_FORMATS.iter().find(|(k, _)| *k == t).map(|(_, v)| *v).unwrap_or(t));
            last = e;
        }
        out.push_str(&f[last..]);
        f = out;
    }
    f
}

/// The end of `\[[^\[]*\]` starting at `i`.
fn bracket_end(s: &str, i: usize) -> Option<usize> {
    let b = s.as_bytes();
    if b.get(i) != Some(&b'[') {
        return None;
    }
    let stop = s[i + 1..].find('[').map_or(s.len(), |p| i + 1 + p);
    s[i + 1..stop].rfind(']').map(|p| i + 1 + p + 1)
}

const TOKENS: &[&str] = &[
    "eHHmm",
    "hmmss",
    "Hmmss",
    "hmm",
    "Hmm",
    "Mo",
    "MMMM",
    "MMM",
    "MM",
    "M",
    "Do",
    "DDDo",
    "DDDD",
    "DDD",
    "DD",
    "D",
    "dddd",
    "ddd",
    "dd",
    "do",
    "d",
    "wo",
    "ww",
    "w|",
    "w",
    "Wo",
    "WW",
    "W|",
    "W",
    "Qo",
    "Q",
    "NNNNN",
    "NNNN",
    "NNN",
    "NN",
    "N",
    "YYYYYY",
    "YYYYY",
    "YYYY",
    "YY",
    "yyyy",
    "yyy",
    "yy",
    "yo",
    "y",
    "ggggg",
    "gggg",
    "gg",
    "GGGGG",
    "GGGG",
    "GG",
    "e",
    "E",
    "a",
    "A",
    "hh",
    "h",
    "HH",
    "H",
    "kk",
    "k",
    "mm",
    "m",
    "ss",
    "s",
    "SSSSSSSSS",
    "SSSSSSSS",
    "SSSSSSS",
    "SSSSSS",
    "SSSSS",
    "SSSS",
    "SSS",
    "SS",
    "S",
    "x",
    "X",
    "zz",
    "z",
    "ZZ",
    "Z",
];

/// Splits on moment's `formattingTokens`. Line terminators match nothing and drop out.
fn tokenize(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < s.len() {
        if let Some(e) = bracket_end(s, i) {
            out.push(s[i..e].to_string());
            i = e;
            continue;
        }
        if s[i..].starts_with("\\e") {
            out.push("\\e".into());
            i += 2;
            continue;
        }
        let mut j = i;
        if s.as_bytes()[j] == b'\\' && j + 1 < s.len() {
            j += 1;
        }
        let rest = &s[j..];
        let len = TOKENS.iter().find(|t| rest.starts_with(**t)).map(|t| t.len());
        let len = match len {
            Some(l) => l,
            None => {
                let c = rest.chars().next().unwrap();
                if matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}') {
                    i = j + c.len_utf8();
                    continue;
                }
                c.len_utf8()
            }
        };
        out.push(s[i..j + len].to_string());
        i = j + len;
    }
    out
}

fn remove_formatting(tok: &str) -> String {
    if tok.starts_with('[') && tok.len() > 1 {
        let t = tok.strip_prefix('[').unwrap();
        return t.strip_suffix(']').unwrap_or(t).to_string();
    }
    tok.replace('\\', "")
}
