//! Checks that the time to cook a repeated pattern grows about linearly with its length.
//! It compares CPU times of one thread at two lengths, so the machine's speed and load don't matter.

use pretty_text_engine::Engine;
use pretty_text_engine::discourse::{DefaultHost, unicode_replacements};
use serde_json::{Value, json};

const SHORT: usize = 16_000;
const LONG: usize = 64_000;
/// Four times the length takes about 4 times as long when the growth is linear, and 16 times when it is quadratic.
const MAX_GROWTH: f64 = 9.0;
/// Faster cooks than this are too short to compare.
const MIN_MS: f64 = 4.0;
const TRIES: usize = 6;

/// Patterns like those in markdown-it's own `test/pathological.mjs`: a part before the repeated unit, the unit, and a part after it.
const CASES: &[(&str, &str, &str)] = &[
    ("", "*a **a ", ""),
    ("", "a_ ", ""),
    ("", "_a ", ""),
    ("", "a]", ""),
    ("", "[a", ""),
    ("", "*a_ ", ""),
    ("", "a**b", "c* "),
    ("", "a <!A ", ""),
    ("", "a <!-- ", ""),
    ("", "a <?", ""),
    ("", "a <![CDATA[", ""),
    ("", "[", "a"),
    ("", "> ", "a"),
    ("", "`a", ""),
    ("", "\\", ""),
    ("", "&", ""),
    ("", "a\n\n", ""),
    ("", "word ", ""),
];

fn build(prefix: &str, unit: &str, suffix: &str, len: usize) -> String {
    let mut text = prefix.to_string();
    while text.len() < len {
        text.push_str(unit);
    }
    text + suffix
}

fn cpu_ms() -> f64 {
    let mut t = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    assert_eq!(unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut t) }, 0);
    t.tv_sec as f64 * 1e3 + t.tv_nsec as f64 / 1e6
}

fn time(engine: &Engine, text: &str) -> f64 {
    let start = cpu_ms();
    std::hint::black_box(engine.cook(text));
    cpu_ms() - start
}

fn engine(site_settings: &str, words: bool) -> Engine {
    let read = |s: &str| serde_json::from_str::<Value>(s).unwrap();
    let mut options = read(include_str!("../../fixtures/options.json"));
    options["siteSettings"] = read(site_settings);
    if words {
        let word = |w: &str| {
            let cjk = r"[\u4E00-\u9FFF]";
            let letter = r"[\p{L}\p{M}\p{N}\p{Pc}]";
            format!("(?:(?<!{letter})|(?<={cjk})|(?={cjk}))({w})(?:(?!{letter})|(?={cjk})|(?<={cjk}))")
        };
        let censored = json!({ word(r"bad|spam\S{0,20}link|(?:(?<!\S)\S*|(?<=\S)(?:(?![\u4E00-\u9FFF])[\p{L}\p{M}\p{N}\p{Pc}])*)ass|a\.b|word\S*"): { "case_sensitive": false } });
        options["censoredRegexp"] = json!([censored]);
        options["watchedWordsReplace"] = json!({ word("nope"): { "word": "nope", "replacement": "yep", "case_sensitive": false } });
        options["watchedWordsLink"] = json!({ word("site"): { "word": "site", "replacement": "https://a.com", "case_sensitive": false } });
    }
    let mut engine = Engine::with_extensions(&options, Box::new(DefaultHost), &pretty_text_extensions::ALL.iter().collect::<Vec<_>>()).unwrap();
    let emoji = json!({ "😀": "grinning_face", "❤": "heart" });
    engine.md.discourse.emoji_unicode_replacements = unicode_replacements(&emoji).into();
    engine
}

/// The lowest times seen, once their ratio is within the limit or the tries run out.
fn measure(engine: &Engine, (prefix, unit, suffix): (&str, &str, &str)) -> (f64, f64) {
    let (short, long) = (build(prefix, unit, suffix, SHORT), build(prefix, unit, suffix, LONG));
    let (mut a, mut b) = (f64::MAX, f64::MAX);
    for _ in 0..TRIES {
        b = b.min(time(engine, &long));
        if b < MIN_MS {
            break;
        }
        a = a.min(time(engine, &short));
        if b / a < MAX_GROWTH {
            break;
        }
    }
    (a, b)
}

fn check(site_settings: &'static str, words: bool) {
    let run = move || {
        let engine = engine(site_settings, words);
        engine.cook("Warm up: a@b.com http://a.com :) *a* [b]a[/b] @a #a <b>a</b>");
        let slow: Vec<String> = CASES
            .iter()
            .copied()
            .filter_map(|case| {
                let (a, b) = measure(&engine, case);
                (b >= MIN_MS && b / a >= MAX_GROWTH).then(|| format!("{case:?}: {a:.1} ms at {SHORT} bytes, {b:.1} ms at {LONG}"))
            })
            .collect();
        assert!(slow.is_empty(), "these grow faster than linearly:\n{}", slow.join("\n"));
    };
    std::thread::Builder::new().stack_size(1 << 30).spawn(run).unwrap().join().unwrap();
}

#[test]
fn repeated_patterns_cook_in_linear_time() {
    check(include_str!("../../fixtures/settings.json"), false);
}

#[test]
fn repeated_patterns_cook_in_linear_time_with_other_settings() {
    check(include_str!("../../fixtures/settings_alt.json"), false);
}

#[test]
fn repeated_patterns_cook_in_linear_time_with_watched_words() {
    check(include_str!("../../fixtures/settings.json"), true);
}
