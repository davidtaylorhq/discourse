//! Discourse core's markdown-it configuration, features and sanitizer.

pub mod bbcode;
pub mod emoji;
pub mod features;
pub mod jsregex;
pub mod render;
pub mod sanitize;
pub mod words;

use crate::mdit::{self, MarkdownIt};
use serde_json::Value;
use std::collections::HashMap;

/// Lookups that the Ruby application answers. The defaults are for tests and the warm-up.
pub trait Host: Send + Sync {
    fn t(&self, key: &str) -> String {
        key.to_string()
    }
    fn avatar_template(&self, username: &str) -> String {
        format!("/user_avatar/localhost/{username}/{{size}}/1_2.png")
    }
    fn lookup_primary_user_group(&self, _username: &str) -> Option<String> {
        None
    }
    fn format_username(&self, username: &str) -> String {
        username.to_string()
    }
    /// Short upload URL to (url, short_path, base62_sha1).
    fn lookup_upload_urls(&self, _urls: &[String]) -> HashMap<String, (String, String, String)> {
        HashMap::new()
    }
    /// The avatar and group of a quoted post, from a host that knows posts and not users.
    fn quoted_post(&self, _post_number: Option<i64>, _topic_id: Option<i64>) -> Option<QuotedPost> {
        None
    }
    fn get_topic_info(&self, _topic_id: i64) -> Option<(String, String)> {
        None
    }
    /// The HTML of a onebox the client already loaded.
    fn lookup_onebox(&self, _url: &str) -> Option<String> {
        None
    }
    /// An inline onebox the client already looked up; `None` while it hasn't been.
    fn lookup_inline_onebox(&self, _url: &str) -> Option<InlineOnebox> {
        None
    }
    fn hashtag_lookup(&self, _slug: &str) -> Option<HashtagResult> {
        None
    }
}

pub struct QuotedPost {
    pub avatar_html: String,
    pub group: String,
}

/// An empty title means the lookup found nothing.
pub struct InlineOnebox {
    pub title: String,
    pub css_class: String,
}

pub struct HashtagResult {
    pub relative_url: String,
    pub r#type: String,
    pub slug: String,
    pub id: String,
    pub r#ref: String,
    pub text: String,
    pub style_type: Option<String>,
    pub icon: Option<String>,
    pub emoji: Option<String>,
}

pub struct DefaultHost;
impl Host for DefaultHost {}

/// Core feature ids, in `features/index.js` order.
pub const CORE_FEATURES: &[&str] = &[
    "watched-words",
    "upload-protocol",
    "text-post-process",
    "table",
    "quotes",
    "paragraph",
    "onebox",
    "newline",
    "mentions",
    "image-grid",
    "image-controls",
    "html-img",
    "hashtag-autocomplete",
    "emoji",
    "d-wrap",
    "custom-typographer-replacements",
    "code",
    "censored",
    "bbcode-inline",
    "bbcode-block",
    "anchor",
];

/// Extensions whose rules read feature flags other than their own, which `featuresOverride` would change.
const OVERRIDE_UNSUPPORTED: &[&str] = &["discourse-math"];

/// JavaScript truthiness.
fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0 && !f.is_nan()),
        Value::String(s) => !s.is_empty(),
        _ => true,
    }
}

enum Override {
    List(Vec<Value>),
    Text(String),
}

impl Override {
    /// `featuresOverride.includes(name)`
    fn includes(&self, name: &str) -> bool {
        match self {
            Override::List(l) => l.iter().any(|v| v.as_str() == Some(name)),
            Override::Text(t) => t.contains(name),
        }
    }
}

/// `options.discourse.features` once setup has run the option callbacks and `featuresOverride`.
pub struct Features {
    on: std::collections::HashSet<String>,
    explicit: HashMap<String, bool>,
    over: Option<Override>,
}

impl Features {
    pub fn new(options: &Value) -> Result<Features, String> {
        let ss = &options["siteSettings"];
        let explicit_obj = options.get("features").and_then(|f| f.as_object());
        let mut values: HashMap<String, Value> = explicit_obj.map(|o| o.iter().map(|(k, v)| (k.clone(), v.clone())).collect()).unwrap_or_default();
        // The core option callbacks overwrite these whatever `features` says.
        let set = |values: &mut HashMap<String, Value>, k: &str, v: bool| {
            values.insert(k.into(), Value::Bool(v));
        };
        set(&mut values, "emoji", !truthy(options.get("disableEmojis").unwrap_or(&Value::Null)) && truthy(&ss["enable_emoji"]));
        set(&mut values, "emojiShortcuts", truthy(&ss["enable_emoji_shortcuts"]));
        set(&mut values, "inlineEmoji", truthy(&ss["enable_inline_emoji_translation"]));
        set(&mut values, "mentions", truthy(&ss["enable_mentions"]));
        set(&mut values, "unicodeUsernames", truthy(&ss["unicode_usernames"]));
        set(&mut values, "bbcode-inline", true);
        let over = match options.get("featuresOverride") {
            Some(v) if truthy(v) => Some(match v {
                Value::Array(a) => Override::List(a.clone()),
                Value::String(t) => Override::Text(t.clone()),
                _ => return Err("featuresOverride must be a list".into()),
            }),
            _ => None,
        };
        let mut on = std::collections::HashSet::new();
        for name in CORE_FEATURES.iter().map(|n| n.to_string()).chain(values.keys().cloned()) {
            let enabled = match &over {
                Some(o) => o.includes(&name),
                None => values.get(&name).is_none_or(|v| v.is_null() || truthy(v)),
            };
            if enabled {
                on.insert(name);
            }
        }
        let explicit = explicit_obj.map(|o| o.iter().map(|(k, v)| (k.clone(), v.is_null() || truthy(v))).collect()).unwrap_or_default();
        Ok(Features { on, explicit, over })
    }

    pub fn on(&self, name: &str) -> bool {
        self.on.contains(name)
    }

    /// Whether an extension's feature is on, given what its settings say.
    pub fn extension(&self, feature: &str, enabled: bool) -> Result<bool, String> {
        match &self.over {
            Some(o) if o.includes(feature) && OVERRIDE_UNSUPPORTED.contains(&feature) => Err(format!("featuresOverride with {feature}")),
            Some(o) => Ok(o.includes(feature)),
            // An extension's option callback may or may not overwrite `features[feature]`, so a false one is ambiguous.
            None if self.explicit.get(feature) == Some(&false) => Err(format!("features.{feature}")),
            None => Ok(enabled),
        }
    }
}

/// `paths`, for the `getURL` that `pretty-text-ruby-interface.js` gives the engine.
pub struct Paths {
    pub base_uri: String,
    cdn: String,
    s3_cdn: String,
    s3_base_url: String,
}

impl Paths {
    fn new(paths: &Value) -> Paths {
        // Template strings and `replace` turn a missing value into "undefined" and null into "null".
        let js_string = |k: &str| match paths.get(k) {
            None => "undefined".to_string(),
            Some(Value::Null) => "null".to_string(),
            Some(Value::String(s)) => s.clone(),
            Some(v) => v.to_string(),
        };
        let truthy_text = |k: &str| match paths.get(k) {
            Some(Value::String(s)) => s.clone(),
            Some(v) if truthy(v) => v.to_string(),
            _ => String::new(),
        };
        Paths { base_uri: js_string("baseUri"), cdn: truthy_text("CDN"), s3_cdn: truthy_text("S3CDN"), s3_base_url: js_string("S3BaseUrl") }
    }

    /// `getURL` from the Ruby interface. Its CDN pattern only matches URLs that start with a backslash.
    pub fn get_url(&self, url: &str) -> String {
        let url = emoji::get_url(url, &self.base_uri);
        let b = url.as_bytes();
        if !self.cdn.is_empty() && b.len() > 2 && b[0] == b'\\' && b[1] == b'/' && b[2] != b'\\' && b[2] != b'/' {
            return format!("{}{url}", self.cdn);
        }
        if self.s3_cdn.is_empty() {
            return url;
        }
        match url.find(&self.s3_base_url) {
            Some(i) => {
                let end = i + self.s3_base_url.len();
                format!("{}{}{}", &url[..i], js_substitution(&self.s3_cdn, &url[i..end], &url[..i], &url[end..]), &url[end..])
            }
            None => url,
        }
    }
}

/// `GetSubstitution` for a string pattern, which has no capture groups.
fn js_substitution(replacement: &str, matched: &str, before: &str, after: &str) -> String {
    if !replacement.contains('$') {
        return replacement.to_string();
    }
    let mut out = String::new();
    let mut chars = replacement.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '$' {
            out.push(c);
            continue;
        }
        match chars.peek() {
            Some('$') => out.push('$'),
            Some('&') => out.push_str(matched),
            Some('`') => out.push_str(before),
            Some('\'') => out.push_str(after),
            _ => {
                out.push('$');
                continue;
            }
        }
        chars.next();
    }
    out
}

/// The JavaScript markdown-it rule names `markdownItRules` may enable, in every chain.
const MARKDOWN_IT_RULES: &[&str] = &[
    "normalize",
    "block",
    "strip_references",
    "inline",
    "linkify",
    "replacements",
    "smartquotes",
    "text_join",
    "table",
    "code",
    "fence",
    "blockquote",
    "hr",
    "list",
    "reference",
    "html_block",
    "heading",
    "lheading",
    "paragraph",
    "text",
    "newline",
    "escape",
    "backticks",
    "strikethrough",
    "emphasis",
    "link",
    "image",
    "autolink",
    "html_inline",
    "entity",
    "balance_pairs",
    "fragments_join",
];

/// `markdownItRules`: when set, the engine starts from markdown-it's "zero" preset and enables these.
pub fn markdown_it_rules(options: &Value) -> Result<Option<Vec<String>>, String> {
    let list = match options.get("markdownItRules") {
        Some(v) if truthy(v) => match v {
            Value::Array(a) => a.clone(),
            v => vec![v.clone()],
        },
        _ => return Ok(None),
    };
    let mut rules = Vec::new();
    let mut missed = Vec::new();
    for v in &list {
        match v.as_str() {
            Some(n) if MARKDOWN_IT_RULES.contains(&n) => rules.push(n.to_string()),
            _ => missed.push(match v {
                Value::String(s) => s.clone(),
                v => v.to_string(),
            }),
        }
    }
    if !missed.is_empty() {
        return Err(format!("MarkdownIt. Failed to enable unknown rule(s): {}", missed.join(",")));
    }
    Ok(Some(rules))
}

/// Why these options are malformed, if they are: PrettyText would throw while setting up.
pub fn invalid_options(options: &Value) -> Option<String> {
    Features::new(options).err().or_else(|| markdown_it_rules(options).err())
}

/// `md.options.discourse`
pub struct EngineConfig {
    pub mentions: bool,
    pub unicode_usernames: bool,
    pub features: Features,
    /// `features.emoji`
    pub emoji: bool,
    /// `features.emojiShortcuts` and `features.inlineEmoji`, which the emoji rule reads.
    pub emoji_rule_shortcuts: bool,
    pub emoji_rule_inline: bool,
    /// `features.hashtag-autocomplete`
    pub hashtags: bool,
    /// The `enable_emoji` site setting, which `disableEmojis` leaves alone.
    pub enable_emoji: bool,
    pub emoji_shortcuts: bool,
    pub inline_emoji: bool,
    pub emoji_set: String,
    pub emoji_cdn_url: String,
    pub custom_emoji: HashMap<String, String>,
    pub custom_emoji_translation: Vec<(String, String)>,
    pub emoji_deny_list: Vec<String>,
    pub emoji_unicode_replacements: std::sync::Arc<HashMap<String, String>>,
    pub default_code_lang: String,
    pub max_oneboxes: usize,
    pub secure_uploads: bool,
    pub previewing: bool,
    pub paths: Paths,
    pub topic_id: Option<i64>,
    pub post_id: Option<i64>,
    pub force_quote_link: bool,
    /// Whether the host can look up topics for quotes. `getTopicInfo: false` says that it can't.
    pub topic_info: bool,
    pub avatar_sizes: Vec<u32>,
    pub translations: std::sync::Arc<emoji::Translations>,
    pub allowed_href_schemes: Vec<String>,
    pub allowed_iframes: Vec<String>,
    pub host: Box<dyn Host>,
    pub censored: Vec<words::Censor>,
    pub watched: words::Watched,
    pub emoji_watched: words::EmojiWords,
    pub mention_re: &'static regex::Regex,
}

/// Per-cook state (`options.discourse.hoisted`, caches).
#[derive(Default)]
pub struct CookEnv {
    pub hoisted: Vec<(String, String)>,
    pub guid_seed: u64,
}

impl CookEnv {
    pub fn guid(&mut self) -> String {
        // xorshift64*; only needs to be unique within one cook.
        let mut x = self.guid_seed;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.guid_seed = x;
        let a = x.wrapping_mul(0x2545F4914F6CDD1D);
        let b = a.rotate_left(29) ^ 0x9E3779B97F4A7C15;
        let hex = format!("{a:016x}{b:016x}");
        format!("{}-{}-4{}-{}{}-{}", &hex[0..8], &hex[8..12], &hex[12..15], ["8", "9", "a", "b"][(b & 3) as usize], &hex[15..18], &hex[18..30])
    }
}

pub struct Engine {
    pub md: MarkdownIt,
    pub allow: sanitize::AllowList,
    pub sanitize: bool,
}

/// Why the engine can't cook with these options the way PrettyText would, if it can't.
pub fn unsupported_options(options: &Value) -> Option<String> {
    words::check(options).err()
}

/// The limit `oneboxes >= max_oneboxes_per_post` sets in JavaScript, where a missing or non-numeric setting sets none.
fn max_oneboxes(v: Option<&Value>) -> usize {
    let n = match v {
        None => f64::NAN,
        Some(Value::Null) => 0.0,
        Some(Value::Bool(b)) => *b as u8 as f64,
        Some(Value::Number(n)) => n.as_f64().unwrap_or(f64::NAN),
        Some(Value::String(s)) => match mdit::utils::js_trim(s) {
            "" => 0.0,
            t => t.parse().unwrap_or(f64::NAN),
        },
        Some(_) => f64::NAN,
    };
    if n.is_nan() {
        usize::MAX
    } else {
        n.max(0.0).ceil().min(usize::MAX as f64) as usize
    }
}

fn s<'a>(v: &'a Value, k: &str) -> &'a str {
    v.get(k).and_then(|x| x.as_str()).unwrap_or("")
}

fn b(v: &Value, k: &str) -> bool {
    v.get(k).and_then(|x| x.as_bool()).unwrap_or(false)
}

impl Engine {
    /// `options` holds the PrettyText cook options with `siteSettings` inside.
    pub fn new(options: &Value) -> Engine {
        Self::with_host(options, Box::new(DefaultHost))
    }

    pub fn with_host(options: &Value, host: Box<dyn Host>) -> Engine {
        Self::with_extensions(options, host, &[]).expect("no extensions to fail")
    }

    /// Builds an engine with extensions, set up in the given order after core's features.
    pub fn with_extensions(options: &Value, host: Box<dyn Host>, extensions: &[&crate::ext::Factory]) -> Result<Engine, String> {
        let ss = &options["siteSettings"];
        let previewing = b(options, "previewing");
        let unicode_usernames = b(ss, "unicode_usernames");
        let mut custom_emoji = HashMap::new();
        if let Some(obj) = options.get("customEmoji").and_then(|x| x.as_object()) {
            for (k, v) in obj {
                let url = v.as_str().map(String::from).or_else(|| v.get("url").and_then(|u| u.as_str()).map(String::from));
                if let Some(u) = url {
                    custom_emoji.insert(k.clone(), u);
                }
            }
        }
        let str_list = |k: &str| -> Vec<String> {
            options.get(k).and_then(|x| x.as_array()).map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default()
        };
        let allowed_iframes: Vec<String> = match options.get("allowedIframes").and_then(|x| x.as_array()) {
            Some(a) => a.iter().filter_map(|x| x.as_str().map(String::from)).collect::<Vec<String>>(),
            None => s(ss, "allowed_iframes").split('|').filter(|x| !x.is_empty()).map(String::from).collect(),
        }
        .into_iter()
        .filter(|x| x.matches('/').count() >= 3)
        .collect();
        let custom_emoji_translation: Vec<(String, String)> = options
            .get("customEmojiTranslation")
            .and_then(|x| x.as_object())
            .map(|o| o.iter().filter_map(|(k, v)| v.as_str().map(|v| (k.clone(), v.to_string()))).collect())
            .unwrap_or_default();
        let features = Features::new(options)?;
        let cfg = EngineConfig {
            mentions: features.on("mentions"),
            unicode_usernames,
            emoji: features.on("emoji"),
            emoji_rule_shortcuts: features.on("emojiShortcuts"),
            emoji_rule_inline: features.on("inlineEmoji"),
            hashtags: features.on("hashtag-autocomplete"),
            features,
            enable_emoji: b(ss, "enable_emoji"),
            emoji_shortcuts: b(ss, "enable_emoji_shortcuts"),
            inline_emoji: b(ss, "enable_inline_emoji_translation"),
            emoji_set: s(ss, "emoji_set").to_string(),
            emoji_cdn_url: s(ss, "external_emoji_url").to_string(),
            custom_emoji,
            custom_emoji_translation: custom_emoji_translation.clone(),
            emoji_deny_list: str_list("emojiDenyList"),
            emoji_unicode_replacements: Default::default(),
            default_code_lang: s(ss, "default_code_lang").to_string(),
            max_oneboxes: if s(options, "oneboxLimit") == "none" { usize::MAX } else { max_oneboxes(ss.get("max_oneboxes_per_post")) },
            secure_uploads: b(ss, "secure_uploads"),
            previewing,
            paths: Paths::new(options.get("paths").unwrap_or(&Value::Null)),
            topic_id: options.get("topicId").and_then(|x| x.as_i64()),
            post_id: options.get("postId").and_then(|x| x.as_i64()),
            force_quote_link: b(options, "forceQuoteLink"),
            topic_info: options.get("getTopicInfo").and_then(|x| x.as_bool()).unwrap_or(true),
            avatar_sizes: {
                let mut v: Vec<u32> = (if s(options, "avatar_sizes").is_empty() { s(ss, "avatar_sizes") } else { s(options, "avatar_sizes") })
                    .split('|')
                    .filter_map(|x| x.trim().parse().ok())
                    .collect();
                v.sort();
                v
            },
            translations: emoji::Translations::shared(&custom_emoji_translation),
            allowed_href_schemes: s(ss, "allowed_href_schemes").split('|').filter(|x| !x.is_empty()).map(String::from).collect(),
            allowed_iframes,
            host,
            censored: words::censored(options).unwrap_or_default(),
            watched: words::watched(options).unwrap_or_default(),
            emoji_watched: words::emoji_words(options),
            mention_re: features::mention_regex(unicode_usernames),
        };
        let quotes: Vec<String> = s(ss, "markdown_typographer_quotation_marks").split('|').map(String::from).collect();
        let mut opts = mdit::Options {
            html: true,
            breaks: !b(ss, "traditional_markdown_linebreaks"),
            xhtml_out: false,
            linkify: b(ss, "enable_markdown_linkify"),
            typographer: b(ss, "enable_markdown_typographer"),
            ..Default::default()
        };
        if quotes.len() >= 4 && !s(ss, "markdown_typographer_quotation_marks").is_empty() {
            opts.quotes = [quotes[0].clone(), quotes[1].clone(), quotes[2].clone(), quotes[3].clone()];
        }
        let rules = markdown_it_rules(options)?;
        let mut md = MarkdownIt::new(opts, cfg);
        if let Some(rules) = rules {
            md.zero(&rules);
        }
        md.linkify.set_tlds(s(ss, "markdown_linkify_tlds").split('|').map(String::from).collect());
        md.linkify.fuzzy_link = true;
        features::install(&mut md);
        crate::ext::install(&mut md, extensions, ss)?;
        let mut allow = sanitize::AllowList::new(&md.discourse);
        allow.extend(&md.ext.allow_list);
        Ok(Engine { md, allow, sanitize: !b(options, "disableSanitizer") })
    }

    pub fn cook(&self, raw: &str) -> String {
        self.cook_with_seed(raw, seed())
    }

    /// `seed` keys the hoisted blocks, so it should be unpredictable.
    pub fn cook_with_seed(&self, raw: &str, seed: u64) -> String {
        if raw.is_empty() {
            return String::new();
        }
        let mut env = mdit::Env::default();
        env.discourse.guid_seed = seed | 1;
        let rendered = self.md.render(raw, &mut env);
        let cooked = if self.sanitize { sanitize::sanitize(&rendered, &self.allow) } else { rendered };
        let cooked = crate::mdit::utils::js_trim(&cooked);
        render::unhoist(&env.discourse.hoisted, cooked)
    }
}

/// Reads `{"😀": "grinning_face", …}`, the map `__PrettyText.setUnicode` takes.
pub fn unicode_replacements(map: &Value) -> HashMap<String, String> {
    map.as_object().map(|o| o.iter().filter_map(|(k, v)| v.as_str().map(|v| (k.clone(), v.to_string()))).collect()).unwrap_or_default()
}

fn seed() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(0);
    (t ^ COUNTER.fetch_add(0x9E3779B97F4A7C15, Ordering::Relaxed)) | 1
}
