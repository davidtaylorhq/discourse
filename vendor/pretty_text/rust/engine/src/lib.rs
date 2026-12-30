//! A Rust port of Discourse's PrettyText Markdown engine.

mod cache;
pub mod discourse;
pub mod ext;
pub mod gen;
pub mod linkify;
pub mod mdit;

pub use discourse::Engine;
