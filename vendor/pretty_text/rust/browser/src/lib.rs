//! PrettyText for the composer preview, as a plain WebAssembly module.
//!
//! Strings cross the border as UTF-8 in buffers from `alloc`. A returned buffer starts with its length as a `u32`.
//! frontend/discourse/app/static/markdown-it/rust-engine.js is the other side.

use pretty_text_engine::Engine;
use pretty_text_engine::discourse::{HashtagResult, Host, InlineOnebox, QuotedPost, invalid_options, unsupported_options};
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::HashMap;

#[link(wasm_import_module = "host")]
unsafe extern "C" {
    /// Takes `[name, ...arguments]` as JSON and returns the answer as JSON.
    fn lookup(ptr: *const u8, len: usize) -> *mut u8;
    /// Throws a JavaScript error with this message.
    fn fail(ptr: *const u8, len: usize) -> !;
}

const MAX_DEPTH: u32 = 250;

thread_local! {
    static ENGINE: RefCell<Option<Engine>> = const { RefCell::new(None) };
}

fn throw(message: &str) -> ! {
    unsafe { fail(message.as_ptr(), message.len()) }
}

#[unsafe(no_mangle)]
pub extern "C" fn alloc(len: usize) -> *mut u8 {
    Box::into_raw(vec![0u8; len].into_boxed_slice()).cast()
}

#[unsafe(no_mangle)]
pub extern "C" fn release(ptr: *mut u8, len: usize) {
    drop(unsafe { Box::from_raw(std::ptr::slice_from_raw_parts_mut(ptr, len)) });
}

fn take(ptr: *mut u8, len: usize) -> String {
    let bytes = unsafe { Box::from_raw(std::ptr::slice_from_raw_parts_mut(ptr, len)) };
    String::from_utf8(bytes.into_vec()).unwrap()
}

/// Builds the engine that later cooks use, from PrettyText's options and `extensions`, as JSON.
#[unsafe(no_mangle)]
pub extern "C" fn configure(ptr: *mut u8, len: usize) {
    std::panic::set_hook(Box::new(|info| throw(&info.to_string())));
    let options: Value = serde_json::from_str(&take(ptr, len)).unwrap();
    if let Some(reason) = invalid_options(&options).or_else(|| unsupported_options(&options)) {
        throw(&reason);
    }
    let names: Vec<&str> = options["extensions"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
    let mut engine = pretty_text_extensions::choose(&names)
        .and_then(|extensions| Engine::with_extensions(&options, Box::new(Page), &extensions))
        .unwrap_or_else(|reason| throw(&reason));
    engine.md.options.max_depth = MAX_DEPTH;
    ENGINE.set(Some(engine));
}

#[unsafe(no_mangle)]
pub extern "C" fn cook(ptr: *mut u8, len: usize, seed: f64) -> *mut u8 {
    let markdown = take(ptr, len);
    let html = ENGINE.with_borrow(|engine| engine.as_ref().unwrap().cook_with_seed(&markdown, seed.to_bits()));
    let mut out = Vec::with_capacity(4 + html.len());
    out.extend((html.len() as u32).to_le_bytes());
    out.extend(html.as_bytes());
    Box::into_raw(out.into_boxed_slice()).cast()
}

fn ask(question: Value) -> Value {
    let question = question.to_string();
    unsafe {
        let answer = lookup(question.as_ptr(), question.len());
        let len = u32::from_le_bytes(*answer.cast::<[u8; 4]>()) as usize;
        let bytes = Box::from_raw(std::ptr::slice_from_raw_parts_mut(answer, 4 + len));
        serde_json::from_slice(&bytes[4..]).unwrap()
    }
}

fn text(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_string()
}

/// Answers the engine's lookups from the page.
struct Page;

impl Host for Page {
    fn t(&self, key: &str) -> String {
        text(&ask(json!(["translate", key])))
    }

    fn format_username(&self, username: &str) -> String {
        text(&ask(json!(["formatUsername", username])))
    }

    fn quoted_post(&self, post_number: Option<i64>, topic_id: Option<i64>) -> Option<QuotedPost> {
        let post = ask(json!(["quotedPost", post_number, topic_id]));
        Some(QuotedPost { avatar_html: text(&post["avatar"]), group: text(&post["group"]) })
    }

    fn lookup_onebox(&self, url: &str) -> Option<String> {
        ask(json!(["onebox", url])).as_str().map(String::from)
    }

    fn lookup_inline_onebox(&self, url: &str) -> Option<InlineOnebox> {
        let onebox = ask(json!(["inlineOnebox", url]));
        onebox.is_object().then(|| InlineOnebox { title: text(&onebox["title"]), css_class: text(&onebox["css_class"]) })
    }

    // The composer resolves uploads and hashtags after it renders the preview.
    fn lookup_upload_urls(&self, _urls: &[String]) -> HashMap<String, (String, String, String)> {
        HashMap::new()
    }

    fn hashtag_lookup(&self, _slug: &str) -> Option<HashtagResult> {
        None
    }
}
