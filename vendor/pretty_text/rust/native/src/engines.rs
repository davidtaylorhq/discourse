//! Built engines, kept for later cooks with the same options.
//!
//! A cook takes an engine out of the list and puts it back, so no two cooks share one, on any thread or fiber.
//! The lock is only held between calls to Ruby, so a fork or a thread switch never happens while it is.

use crate::Failure;
use crate::host::{Cook, RubyHost, SharedHost, translate};
use pretty_text_engine::Engine;
use pretty_text_engine::discourse::{invalid_options, unicode_replacements, unsupported_options};
use serde_json::Value as Json;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

const MAX_IDLE: usize = 8;
/// A stack overflow would leak the whole cook: Ruby raises `SystemStackError` by jumping over Rust's frames. A fiber's stack has room for this many blocks.
const MAX_DEPTH: u32 = 250;

static IDLE: Mutex<Vec<Ready>> = Mutex::new(Vec::new());
static UNICODE_REPLACEMENTS: Mutex<Option<Arc<HashMap<String, String>>>> = Mutex::new(None);
static BUILT: AtomicU64 = AtomicU64::new(0);
static REUSED: AtomicU64 = AtomicU64::new(0);

#[derive(PartialEq)]
pub struct Key {
    pub options: String,
    pub extensions: Vec<String>,
}

struct Ready {
    key: Key,
    engine: Engine,
    host: Arc<RubyHost>,
    /// They can change while the options stay the same: another locale, another site, or an edited text.
    translations: Vec<(String, String)>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

pub fn cook(cook: &Cook, markdown: &str, key: Key) -> Result<String, Failure> {
    let mut ready = match take(&key).filter(|r| r.translations.iter().all(|(k, text)| translate(cook, k) == *text)) {
        Some(ready) => {
            REUSED.fetch_add(1, Ordering::Relaxed);
            ready
        }
        None => build(cook, key)?,
    };
    ready.engine.md.discourse.topic_id = cook.post.topic_id;
    ready.engine.md.discourse.post_id = cook.post.post_id;
    let seed = cook.random_seed();
    let html = {
        let _attached = ready.host.attach(cook);
        ready.engine.cook_with_seed(markdown, seed)
    };
    if !cook.failed() {
        put_back(ready);
    }
    Ok(html)
}

fn take(key: &Key) -> Option<Ready> {
    let mut idle = lock(&IDLE);
    let i = idle.iter().position(|r| r.key == *key)?;
    Some(idle.remove(i))
}

/// Keeps the most recently used engines, one per key.
fn put_back(ready: Ready) {
    let mut idle = lock(&IDLE);
    idle.retain(|r| r.key != ready.key);
    if idle.len() >= MAX_IDLE {
        idle.remove(0);
    }
    idle.push(ready);
}

fn build(cook: &Cook, key: Key) -> Result<Ready, Failure> {
    let options: Json = serde_json::from_str(&key.options).map_err(|e| Failure::InvalidOptions(e.to_string()))?;
    if !options.is_object() {
        return Err(Failure::InvalidOptions("options must be an object".into()));
    }
    if let Some(reason) = invalid_options(&options) {
        return Err(Failure::InvalidOptions(reason));
    }
    if let Some(reason) = unsupported_options(&options) {
        return Err(Failure::Unsupported(reason));
    }
    let extensions = pretty_text_extensions::choose(&key.extensions).map_err(Failure::Unsupported)?;
    let host = Arc::new(RubyHost::new(&options));
    let mut engine = {
        let _attached = host.attach(cook);
        Engine::with_extensions(&options, Box::new(SharedHost(host.clone())), &extensions).map_err(Failure::Unsupported)?
    };
    if let Some(map) = lock(&UNICODE_REPLACEMENTS).as_ref() {
        engine.md.discourse.emoji_unicode_replacements = map.clone();
    }
    BUILT.fetch_add(1, Ordering::Relaxed);
    engine.md.options.max_depth = MAX_DEPTH;
    let translations = host.finish_recording();
    Ok(Ready { key, engine, host, translations })
}

pub fn set_unicode_replacements(json: &str) -> Result<(), String> {
    let map: Json = serde_json::from_str(json).map_err(|e| e.to_string())?;
    *lock(&UNICODE_REPLACEMENTS) = Some(Arc::new(unicode_replacements(&map)));
    clear();
    Ok(())
}

pub fn clear() {
    lock(&IDLE).clear();
}

/// Engines built, cooks that reused one, and engines kept now.
pub fn stats() -> (u64, u64, usize) {
    (BUILT.load(Ordering::Relaxed), REUSED.load(Ordering::Relaxed), lock(&IDLE).len())
}
