//! PrettyText as a WebAssembly component: the host answers the lookups that need its database.

use discourse::pretty_text::host;
use exports::discourse::pretty_text::engine::{CookError, Guest as EngineGuest};
use pretty_text_engine::discourse::{invalid_options, unicode_replacements, unsupported_options, HashtagResult, Host};
use pretty_text_engine::ext::Factory;
use pretty_text_engine::Engine;
use serde_json::Value;
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

wit_bindgen::generate!({ path: "wit", world: "pretty-text" });

static UNICODE_REPLACEMENTS: Mutex<Option<Arc<HashMap<String, String>>>> = Mutex::new(None);
static EXTENSIONS: Mutex<Vec<&Factory>> = Mutex::new(Vec::new());

/// The engine of the last cook, reused while the options stay the same.
struct Cached {
    options: String,
    engine: Engine,
    lookups: Arc<HostLookups>,
}

thread_local! {
    static CACHED: RefCell<Option<Cached>> = const { RefCell::new(None) };
}

fn forget_engine() {
    CACHED.with(|c| c.borrow_mut().take());
}

struct Component;

impl EngineGuest for Component {
    fn set_emoji_unicode_replacements(json: String) -> Result<(), String> {
        let map: Value = serde_json::from_str(&json).map_err(|e| e.to_string())?;
        *UNICODE_REPLACEMENTS.lock().unwrap() = Some(Arc::new(unicode_replacements(&map)));
        forget_engine();
        Ok(())
    }

    fn use_extensions(names: Vec<String>) -> Result<(), String> {
        *EXTENSIONS.lock().unwrap() = pretty_text_extensions::choose(&names)?;
        forget_engine();
        Ok(())
    }

    fn cook(markdown: String, options: String) -> Result<String, CookError> {
        CACHED.with(|cached| {
            let mut cached = cached.borrow_mut();
            if cached.as_ref().is_none_or(|c| c.options != options) {
                *cached = None;
                *cached = Some(build(options)?);
            }
            let cached = cached.as_ref().unwrap();
            cached.lookups.reset();
            Ok(cached.engine.cook_with_seed(&markdown, host::random_u64()))
        })
    }
}

/// After the snapshot, allocates from new pages past its end, so a cook doesn't write into the snapshot's free chunks.
struct Allocator;

struct Arena(std::cell::UnsafeCell<dlmalloc::Dlmalloc>);

// Wasm without threads: one caller at a time.
unsafe impl Sync for Arena {}

static ARENA: Arena = Arena(std::cell::UnsafeCell::new(dlmalloc::Dlmalloc::new()));

/// The memory size when the snapshot was taken; zero before then.
static mut SNAPSHOT_END: usize = 0;

fn snapshot_end() -> usize {
    unsafe { SNAPSHOT_END }
}

fn arena() -> &'static mut dlmalloc::Dlmalloc {
    unsafe { &mut *ARENA.0.get() }
}

unsafe impl std::alloc::GlobalAlloc for Allocator {
    unsafe fn alloc(&self, layout: std::alloc::Layout) -> *mut u8 {
        if snapshot_end() == 0 {
            return unsafe { std::alloc::System.alloc(layout) };
        }
        unsafe { arena().malloc(layout.size(), layout.align()) }
    }

    unsafe fn alloc_zeroed(&self, layout: std::alloc::Layout) -> *mut u8 {
        if snapshot_end() == 0 {
            return unsafe { std::alloc::System.alloc_zeroed(layout) };
        }
        unsafe { arena().calloc(layout.size(), layout.align()) }
    }

    // Memory from the snapshot is never freed: the instance is short-lived, and freeing would write to snapshot pages.
    unsafe fn dealloc(&self, ptr: *mut u8, layout: std::alloc::Layout) {
        let end = snapshot_end();
        if end == 0 {
            unsafe { std::alloc::System.dealloc(ptr, layout) }
        } else if ptr as usize >= end {
            unsafe { arena().free(ptr, layout.size(), layout.align()) }
        }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: std::alloc::Layout, new_size: usize) -> *mut u8 {
        let end = snapshot_end();
        if end == 0 {
            return unsafe { std::alloc::System.realloc(ptr, layout, new_size) };
        }
        if ptr as usize >= end {
            return unsafe { arena().realloc(ptr, layout.size(), layout.align(), new_size) };
        }
        let new = unsafe { arena().malloc(new_size, layout.align()) };
        if !new.is_null() {
            unsafe { std::ptr::copy_nonoverlapping(ptr, new, layout.size().min(new_size)) };
        }
        new
    }
}

#[global_allocator]
static GLOBAL: Allocator = Allocator;

// Leave freed memory as it is: zeroing it makes the snapshot too sparse for Wasmtime to map copy-on-write.
impl crate::Guest for Component {
    fn wizer_initialize() {
        let emoji: Value = serde_json::from_str(include_str!("../warmup/emoji.json")).unwrap();
        let replacements = Arc::new(unicode_replacements(&emoji));
        *UNICODE_REPLACEMENTS.lock().unwrap() = Some(replacements.clone());
        let inputs: Vec<String> = serde_json::from_str(include_str!("../warmup/posts.json")).unwrap();
        let extensions: Vec<&Factory> = pretty_text_extensions::ALL.iter().collect();
        for settings in [include_str!("../../fixtures/settings.json"), include_str!("../../fixtures/settings_alt.json")] {
            let mut options: Value = serde_json::from_str(include_str!("../warmup/options.json")).unwrap();
            options["siteSettings"] = serde_json::from_str(settings).unwrap();
            let mut engine = Engine::with_extensions(&options, Box::new(pretty_text_engine::discourse::DefaultHost), &extensions).unwrap();
            engine.md.discourse.emoji_unicode_replacements = replacements.clone();
            for input in &inputs {
                engine.cook_with_seed(input, 1);
            }
        }
        unsafe { SNAPSHOT_END = core::arch::wasm32::memory_size(0) * 65536 };
    }
}

fn build(options_json: String) -> Result<Cached, CookError> {
    let options: Value = serde_json::from_str(&options_json).map_err(|e| CookError::InvalidOptions(e.to_string()))?;
    if !options.is_object() {
        return Err(CookError::InvalidOptions("options must be an object".into()));
    }
    if let Some(reason) = invalid_options(&options) {
        return Err(CookError::InvalidOptions(reason));
    }
    if let Some(reason) = unsupported_options(&options) {
        return Err(CookError::Unsupported(reason));
    }
    let extensions = EXTENSIONS.lock().unwrap().clone();
    let lookups = Arc::new(HostLookups::new(&options));
    let mut engine = Engine::with_extensions(&options, Box::new(SharedLookups(lookups.clone())), &extensions).map_err(CookError::Unsupported)?;
    if let Some(map) = UNICODE_REPLACEMENTS.lock().unwrap().as_ref() {
        engine.md.discourse.emoji_unicode_replacements = map.clone();
    }
    Ok(Cached { options: options_json, engine, lookups })
}

export!(Component);

/// The lookups `pretty-text-ruby-interface.js` passes to the engine, one cook at a time.
struct HostLookups {
    hashtag_user_ids: Vec<i64>,
    hashtag_types: Vec<String>,
    hashtag_limit: usize,
    hashtags: Mutex<HashMap<String, Option<host::Hashtag>>>,
}

impl HostLookups {
    fn new(options: &Value) -> Self {
        let ids = |v: &Value| -> Vec<i64> {
            match v {
                Value::Array(a) => a.iter().filter_map(|x| x.as_i64()).collect(),
                Value::Number(n) => n.as_i64().into_iter().collect(),
                _ => Vec::new(),
            }
        };
        let hashtag_user_ids = match options.get("hashtagUserIds") {
            Some(v) if !v.is_null() => ids(v),
            _ => ids(options.get("userId").unwrap_or(&Value::Null)),
        };
        HostLookups {
            hashtag_user_ids,
            hashtag_types: options
                .get("hashtagTypesInPriorityOrder")
                .and_then(|x| x.as_array())
                .map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect())
                .unwrap_or_default(),
            hashtag_limit: options.get("hashtagLookupLimit").and_then(|x| x.as_u64()).map_or(usize::MAX, |n| n as usize),
            hashtags: Mutex::new(HashMap::new()),
        }
    }
}

impl HostLookups {
    /// Hashtag lookups are cached and limited per cook.
    fn reset(&self) {
        self.hashtags.lock().unwrap().clear();
    }
}

struct SharedLookups(Arc<HostLookups>);

impl Host for SharedLookups {
    fn t(&self, key: &str) -> String {
        self.0.t(key)
    }

    fn avatar_template(&self, username: &str) -> String {
        self.0.avatar_template(username)
    }

    fn lookup_primary_user_group(&self, username: &str) -> Option<String> {
        self.0.lookup_primary_user_group(username)
    }

    fn format_username(&self, username: &str) -> String {
        self.0.format_username(username)
    }

    fn lookup_upload_urls(&self, urls: &[String]) -> HashMap<String, (String, String, String)> {
        self.0.lookup_upload_urls(urls)
    }

    fn get_topic_info(&self, topic_id: i64) -> Option<(String, String)> {
        self.0.get_topic_info(topic_id)
    }

    fn hashtag_lookup(&self, slug: &str) -> Option<HashtagResult> {
        self.0.hashtag_lookup(slug)
    }
}

impl Host for HostLookups {
    fn t(&self, key: &str) -> String {
        host::translate(key)
    }

    fn avatar_template(&self, username: &str) -> String {
        host::avatar_template(username)
    }

    fn lookup_primary_user_group(&self, username: &str) -> Option<String> {
        Some(host::lookup_primary_user_group(username))
    }

    fn format_username(&self, username: &str) -> String {
        host::format_username(username)
    }

    fn lookup_upload_urls(&self, urls: &[String]) -> HashMap<String, (String, String, String)> {
        host::lookup_upload_urls(urls).into_iter().map(|u| (u.short_url, (u.url, u.short_path, u.base62_sha1))).collect()
    }

    fn get_topic_info(&self, topic_id: i64) -> Option<(String, String)> {
        host::get_topic_info(topic_id).map(|t| (t.href, t.title))
    }

    fn hashtag_lookup(&self, slug: &str) -> Option<HashtagResult> {
        let mut cache = self.hashtags.lock().unwrap();
        if !cache.contains_key(slug) && cache.len() < self.hashtag_limit {
            let found = host::hashtag_lookup(slug, &self.hashtag_user_ids, &self.hashtag_types);
            cache.insert(slug.to_string(), found);
        }
        cache.get(slug).cloned().flatten().map(|h| HashtagResult {
            relative_url: h.relative_url,
            r#type: h.kind,
            slug: h.slug,
            id: h.id,
            r#ref: h.reference,
            text: h.text,
            style_type: h.style_type,
            icon: h.icon,
            emoji: h.emoji,
        })
    }
}
