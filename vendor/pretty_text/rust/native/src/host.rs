//! The engine's lookups, answered by Ruby procs.

use magnus::{ArgList, Error, RArray, RHash, TryConvert, block::Proc};
use pretty_text_engine::discourse::{HashtagResult, Host};
use serde_json::Value as Json;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ptr;
use std::sync::atomic::{AtomicPtr, Ordering};
use std::sync::{Arc, Mutex};

/// The options that change from post to post, which an engine can be reused across.
pub struct Post {
    pub topic_id: Option<i64>,
    pub post_id: Option<i64>,
    hashtag_user_ids: Vec<i64>,
}

impl Post {
    pub fn new(options: &Json) -> Post {
        let id = |k: &str| options.get(k).and_then(|v| v.as_i64());
        let hashtag_user_ids = match options.get("hashtagUserIds") {
            Some(Json::Array(a)) => a.iter().filter_map(|v| v.as_i64()).collect(),
            Some(Json::Number(n)) => n.as_i64().into_iter().collect(),
            None | Some(Json::Null) => id("userId").into_iter().collect(),
            Some(_) => Vec::new(),
        };
        Post { topic_id: id("topicId"), post_id: id("postId"), hashtag_user_ids }
    }
}

/// One cook. It holds Ruby values, so it must stay on the stack, where the GC finds them.
pub struct Cook {
    lookups: RHash,
    pub post: Post,
    error: RefCell<Option<Error>>,
    hashtags: RefCell<HashMap<String, Option<Hashtag>>>,
    /// For tests: panic at the first lookup.
    panic: Cell<bool>,
}

#[derive(Clone)]
struct Hashtag {
    relative_url: String,
    kind: String,
    slug: String,
    id: String,
    reference: String,
    text: String,
    style_type: Option<String>,
    icon: Option<String>,
    emoji: Option<String>,
}

impl Cook {
    pub fn new(lookups: RHash, post: Post, panic: bool) -> Cook {
        Cook { lookups, post, error: RefCell::new(None), hashtags: RefCell::default(), panic: Cell::new(panic) }
    }

    pub fn failed(&self) -> bool {
        self.error.borrow().is_some()
    }

    pub fn take_error(&self) -> Option<Error> {
        self.error.borrow_mut().take()
    }

    pub fn random_seed(&self) -> u64 {
        self.call("random-u64", ()).unwrap_or(0)
    }

    /// Calls a lookup. After one raises, the rest return `None` without calling Ruby, and the cook ends by raising its error.
    fn call<A: ArgList, T: TryConvert>(&self, name: &str, args: A) -> Option<T> {
        self.call_with(name, args, Ok)
    }

    fn call_with<A: ArgList, V: TryConvert, T>(&self, name: &str, args: A, read: impl FnOnce(V) -> Result<T, Error>) -> Option<T> {
        if self.panic.get() {
            panic!("panic in the {name} lookup");
        }
        if self.failed() {
            return None;
        }
        let found = self.lookups.fetch::<_, Proc>(name).and_then(|lookup| lookup.call::<_, V>(args)).and_then(read);
        match found {
            Ok(value) => Some(value),
            Err(error) => {
                *self.error.borrow_mut() = Some(error);
                None
            }
        }
    }
}

/// An engine's host. The engine outlives a cook, so it reaches the current one through `attach`.
pub struct RubyHost {
    cook: AtomicPtr<Cook>,
    hashtag_types: Vec<String>,
    hashtag_limit: usize,
    /// Every translation looked up so far, while the engine is being built.
    recorded: Mutex<Option<Vec<(String, String)>>>,
}

pub struct Attached<'a>(&'a RubyHost);

impl Drop for Attached<'_> {
    fn drop(&mut self) {
        self.0.cook.store(ptr::null_mut(), Ordering::Release);
    }
}

impl RubyHost {
    pub fn new(options: &Json) -> RubyHost {
        RubyHost {
            cook: AtomicPtr::new(ptr::null_mut()),
            hashtag_types: options
                .get("hashtagTypesInPriorityOrder")
                .and_then(|v| v.as_array())
                .map(|a| a.iter().filter_map(|v| v.as_str().map(String::from)).collect())
                .unwrap_or_default(),
            hashtag_limit: options.get("hashtagLookupLimit").and_then(|v| v.as_u64()).map_or(usize::MAX, |n| n as usize),
            recorded: Mutex::new(Some(Vec::new())),
        }
    }

    /// Answers lookups from `cook` until the guard is dropped.
    pub fn attach<'a>(&'a self, cook: &'a Cook) -> Attached<'a> {
        self.cook.store(ptr::from_ref(cook).cast_mut(), Ordering::Release);
        Attached(self)
    }

    /// The translations the engine was built with. Later ones are asked for on every cook.
    pub fn finish_recording(&self) -> Vec<(String, String)> {
        self.recorded.lock().unwrap().take().unwrap_or_default()
    }

    fn cook(&self) -> &Cook {
        // `attach` borrows the cook for as long as the pointer is set.
        unsafe { self.cook.load(Ordering::Acquire).as_ref() }.expect("a lookup outside a cook")
    }
}

pub struct SharedHost(pub Arc<RubyHost>);

pub fn translate(cook: &Cook, key: &str) -> String {
    cook.call("translate", (key,)).unwrap_or_default()
}

fn hashtag(h: RHash) -> Result<Hashtag, Error> {
    Ok(Hashtag {
        relative_url: h.fetch("relative-url")?,
        kind: h.fetch("kind")?,
        slug: h.fetch("slug")?,
        id: h.fetch("id")?,
        reference: h.fetch("reference")?,
        text: h.fetch("text")?,
        style_type: h.fetch("style-type")?,
        icon: h.fetch("icon")?,
        emoji: h.fetch("emoji")?,
    })
}

impl Host for SharedHost {
    fn t(&self, key: &str) -> String {
        let text = translate(self.0.cook(), key);
        if let Some(recorded) = self.0.recorded.lock().unwrap().as_mut() {
            recorded.push((key.to_string(), text.clone()));
        }
        text
    }

    fn avatar_template(&self, username: &str) -> String {
        self.0.cook().call("avatar-template", (username,)).unwrap_or_default()
    }

    fn lookup_primary_user_group(&self, username: &str) -> Option<String> {
        self.0.cook().call("lookup-primary-user-group", (username,))
    }

    fn format_username(&self, username: &str) -> String {
        self.0.cook().call("format-username", (username,)).unwrap_or_default()
    }

    fn lookup_upload_urls(&self, urls: &[String]) -> HashMap<String, (String, String, String)> {
        let read = |found: RArray| {
            (0..found.len())
                .map(|i| {
                    let u: RHash = found.entry(i as isize)?;
                    Ok((u.fetch("short-url")?, (u.fetch("url")?, u.fetch("short-path")?, u.fetch("base62-sha1")?)))
                })
                .collect::<Result<_, Error>>()
        };
        self.0.cook().call_with("lookup-upload-urls", (urls.to_vec(),), read).unwrap_or_default()
    }

    fn get_topic_info(&self, topic_id: i64) -> Option<(String, String)> {
        let read = |info: Option<RHash>| info.map(|i| Ok((i.fetch("href")?, i.fetch("title")?))).transpose();
        self.0.cook().call_with("get-topic-info", (topic_id,), read).flatten()
    }

    fn hashtag_lookup(&self, slug: &str) -> Option<HashtagResult> {
        let cook = self.0.cook();
        let known = cook.hashtags.borrow().get(slug).cloned();
        let found = match known {
            Some(found) => found,
            None if cook.hashtags.borrow().len() >= self.0.hashtag_limit => None,
            None => {
                let args = (slug, cook.post.hashtag_user_ids.clone(), self.0.hashtag_types.clone());
                let found = cook.call_with("hashtag-lookup", args, |h: Option<RHash>| h.map(hashtag).transpose()).flatten();
                cook.hashtags.borrow_mut().insert(slug.to_string(), found.clone());
                found
            }
        };
        found.map(|h| HashtagResult {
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
