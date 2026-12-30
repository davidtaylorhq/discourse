//! plugins/discourse-local-dates/assets/javascripts/lib/discourse-markdown/discourse-local-dates.js

mod moment;
#[rustfmt::skip]
mod tzdata;

use crate::prelude::*;
use moment::Moment;

pub struct LocalDates {
    enabled: bool,
    email_format: String,
    email_timezone: String,
}

/// Attributes as a JS object: insertion order, assignment keeps the position.
#[derive(Clone, Default)]
struct Attrs(Vec<(String, String)>);

impl Attrs {
    fn get(&self, k: &str) -> Option<&str> {
        self.0.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str())
    }
    fn truthy(&self, k: &str) -> Option<&str> {
        self.get(k).filter(|v| !v.is_empty())
    }
    fn set(&mut self, k: &str, v: String) {
        match self.0.iter_mut().find(|(n, _)| n == k) {
            Some(e) => e.1 = v,
            None => self.0.push((k.to_string(), v)),
        }
    }
    fn delete(&mut self, k: &str) {
        self.0.retain(|(n, _)| n != k);
    }
}

impl LocalDates {
    fn add_local_date(&self, mut a: Attrs, out: &mut Vec<Token>) {
        for k in ["timezone", "displayedTimezone"] {
            if a.truthy(k).is_some_and(|tz| !moment::is_listed(tz)) {
                a.delete(k);
            }
        }
        if let Some(tzs) = a.truthy("timezones").map(String::from) {
            let kept: Vec<&str> = tzs.split('|').filter(|tz| moment::is_listed(tz)).collect();
            a.set("timezones", kept.join("|"));
        }
        for k in ["_default", "date"] {
            if let Some(d) = a.truthy(k).map(String::from) {
                a.set(k, moment::normalize_date(&d));
            }
        }
        let input = [a.truthy("_default").or(a.truthy("date")), a.truthy("time")].into_iter().flatten().collect::<Vec<_>>().join("T");
        let mut date_time = Moment::tz_parse(&input, a.truthy("timezone").unwrap_or("Etc/UTC"));
        let email_format = if self.email_format.is_empty() { "YYYY-MM-DDTHH:mm:ssZ" } else { &self.email_format };
        let email_timezone = if self.email_timezone.is_empty() { "Etc/UTC" } else { &self.email_timezone };
        let preview = date_time.utc().tz(email_timezone).format(Some(email_format));
        a.set("emailPreview", preview);

        let mut span = Token::new("span_open", "span", 1).with_attr("class", "discourse-local-date");
        for (k, v) in data_attributes(&a.0, Some("date")) {
            span.attr_set(&k, v);
        }
        out.push(span);
        out.push(Token::text(date_time.utc().format(a.get("format"))));
        out.push(Token::new("span_close", "span", -1));
    }
}

const DATE: u32 = 0;
const RANGE: u32 = 1;

impl Extension for LocalDates {
    const REQUIREMENTS: Requirements = Requirements {
        settings: &["discourse_local_dates_enabled", "discourse_local_dates_email_format", "discourse_local_dates_email_timezone"],
        translations: &[],
    };

    fn new(s: Settings, _: Vec<String>) -> LocalDates {
        LocalDates {
            enabled: setting(&s, "discourse_local_dates_enabled").truthy(),
            email_format: setting(&s, "discourse_local_dates_email_format").text().unwrap_or("").to_string(),
            email_timezone: setting(&s, "discourse_local_dates_email_timezone").text().unwrap_or("").to_string(),
        }
    }
}

impl Plugin for LocalDates {
    fn register(&self) -> Registration {
        let mut r = Registration::new("discourse-local-dates", self.enabled).allow(&[
            "span.discourse-local-date",
            "span[aria-label]",
            "span[data-calendar]",
            "span[data-countdown]",
            "span[data-date]",
            "span[data-displayed-timezone]",
            "span[data-email-preview]",
            "span[data-format]",
            "span[data-ics]",
            "span[data-recurring]",
            "span[data-time]",
            "span[data-timezone]",
            "span[data-timezones]",
        ]);
        r.text_rules.push(TextRule { name: "date".into(), pattern: r"\[date=.+?\]".into() });
        r.text_rules.push(TextRule { name: "date-range".into(), pattern: r"\[date-range .+?\]".into() });
        r
    }

    fn text(&self, rule: u32, matched: &str) -> Vec<Token> {
        let mut out = Vec::new();
        let parsed = parse_bbcode_tag(matched);
        match (rule, parsed) {
            (DATE, Some(t)) if t.tag == "date" => self.add_local_date(Attrs(t.attrs), &mut out),
            (RANGE, Some(t)) if t.tag == "date-range" => {
                let attrs = Attrs(t.attrs);
                let from = attrs.truthy("from").map(String::from);
                let to = attrs.truthy("to").map(String::from);
                for (bound, other, value) in [("from", "to", &from), ("to", "from", &to)] {
                    let Some(value) = value else {
                        continue;
                    };
                    if bound == "to" && from.is_some() {
                        out.push(Token::text("→"));
                    }
                    let mut a = attrs.clone();
                    a.set("range", bound.into());
                    a.delete(bound);
                    a.delete(other);
                    let mut parts = value.split('T');
                    match parts.next() {
                        Some(d) => a.set("date", d.into()),
                        None => a.delete("date"),
                    }
                    match parts.next() {
                        Some(t) => a.set("time", t.into()),
                        None => a.delete("time"),
                    }
                    self.add_local_date(a, &mut out);
                }
            }
            _ => out.push(Token::text(matched)),
        }
        out
    }
}
