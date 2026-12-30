//! PrettyText as a Ruby extension. lib/discourse_pretty_text/native.rb describes the Ruby interface.

mod engines;
mod host;

use engines::Key;
use host::{Cook, Post};
use magnus::{Error, ExceptionClass, RHash, RModule, Ruby, function, prelude::*, value::Lazy};
use std::any::Any;
use std::cell::RefCell;
use std::panic::{AssertUnwindSafe, catch_unwind};

static MODULE: Lazy<RModule> = Lazy::new(|ruby| ruby.define_module("DiscoursePrettyText").unwrap().define_module("Native").unwrap());
static ERROR: Lazy<ExceptionClass> = Lazy::new(|ruby| ruby.get_inner(&MODULE).define_error("Error", ruby.exception_standard_error()).unwrap());
static INVALID_OPTIONS: Lazy<ExceptionClass> = Lazy::new(|ruby| ruby.get_inner(&MODULE).define_error("InvalidOptionsError", ruby.get_inner(&ERROR)).unwrap());
static UNSUPPORTED: Lazy<ExceptionClass> = Lazy::new(|ruby| ruby.get_inner(&MODULE).define_error("UnsupportedError", ruby.get_inner(&ERROR)).unwrap());
static PANIC: Lazy<ExceptionClass> = Lazy::new(|ruby| ruby.get_inner(&MODULE).define_error("PanicError", ruby.get_inner(&ERROR)).unwrap());

pub enum Failure {
    InvalidOptions(String),
    Unsupported(String),
}

thread_local! {
    static PANICKED_AT: RefCell<Option<String>> = const { RefCell::new(None) };
}

fn panic_error(ruby: &Ruby, payload: Box<dyn Any + Send>) -> Error {
    let message = payload.downcast_ref::<String>().cloned().or_else(|| payload.downcast_ref::<&str>().map(|s| s.to_string()));
    let at = PANICKED_AT.take().unwrap_or_default();
    Error::new(ruby.get_inner(&PANIC), format!("{} (at {at})", message.unwrap_or_default()))
}

fn cook_with(ruby: &Ruby, markdown: String, options: String, post: String, extensions: Vec<String>, lookups: RHash, panic: bool) -> Result<String, Error> {
    let invalid = |reason: String| Error::new(ruby.get_inner(&INVALID_OPTIONS), reason);
    let post = Post::new(&serde_json::from_str(&post).map_err(|e| invalid(e.to_string()))?);
    let cook = Cook::new(lookups, post, panic);
    // Magnus turns a panic into Ruby's uncatchable `fatal`, so it must not get that far.
    let result = catch_unwind(AssertUnwindSafe(|| engines::cook(&cook, &markdown, Key { options, extensions })));
    if let Some(error) = cook.take_error() {
        return Err(error);
    }
    match result {
        Ok(Ok(html)) => Ok(html),
        Ok(Err(Failure::InvalidOptions(reason))) => Err(invalid(reason)),
        Ok(Err(Failure::Unsupported(reason))) => Err(Error::new(ruby.get_inner(&UNSUPPORTED), reason)),
        Err(payload) => Err(panic_error(ruby, payload)),
    }
}

fn cook(ruby: &Ruby, markdown: String, options: String, post: String, extensions: Vec<String>, lookups: RHash) -> Result<String, Error> {
    cook_with(ruby, markdown, options, post, extensions, lookups, false)
}

fn cook_and_panic(ruby: &Ruby, markdown: String, options: String, post: String, extensions: Vec<String>, lookups: RHash) -> Result<String, Error> {
    cook_with(ruby, markdown, options, post, extensions, lookups, true)
}

fn set_emoji_unicode_replacements(ruby: &Ruby, json: String) -> Result<(), Error> {
    engines::set_unicode_replacements(&json).map_err(|e| Error::new(ruby.get_inner(&ERROR), e))
}

fn extension_names() -> Vec<String> {
    pretty_text_extensions::ALL.iter().map(|f| f.name.to_string()).collect()
}

#[magnus::init(name = "discourse_pretty_text")]
fn init(ruby: &Ruby) -> Result<(), Error> {
    // This replaces the hook of the Rust code in this library only.
    std::panic::set_hook(Box::new(|info| {
        PANICKED_AT.set(info.location().map(|l| l.to_string()));
    }));
    for class in [&ERROR, &INVALID_OPTIONS, &UNSUPPORTED, &PANIC] {
        Lazy::force(class, ruby);
    }
    let module = ruby.get_inner(&MODULE);
    module.define_singleton_method("cook", function!(cook, 5))?;
    module.define_singleton_method("cook_and_panic", function!(cook_and_panic, 5))?;
    module.define_singleton_method("emoji_unicode_replacements=", function!(set_emoji_unicode_replacements, 1))?;
    module.define_singleton_method("extensions", function!(extension_names, 0))?;
    module.define_singleton_method("clear_engines", function!(engines::clear, 0))?;
    module.define_singleton_method("engine_stats", function!(engines::stats, 0))?;
    Ok(())
}
