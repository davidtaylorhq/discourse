//! plugins/discourse-details/assets/javascripts/lib/discourse-markdown/details.js

use crate::prelude::*;
use pretty_text_engine::mdit::utils::escape_html;

pub struct Details {
    label: String,
    title: String,
}

impl Extension for Details {
    const REQUIREMENTS: Requirements = Requirements { settings: &[], translations: &["post.ai_generated", "post.ai_generated_title"] };

    fn new(_: Settings, translations: Vec<String>) -> Details {
        Details { label: escape_html(&translations[0]), title: escape_html(&translations[1]) }
    }
}

impl Plugin for Details {
    fn register(&self) -> Registration {
        let mut r = Registration::new("details", true).allow(&[
            "summary",
            "summary[title]",
            "details",
            "details[open]",
            "details.ai-quote",
            "details[data-ai-generated=true]",
            "details.elided",
        ]);
        r.bbcode.push(BbcodeRule::new("details", true, BbcodeMode::Hooks(false)));
        r.render_rules.push(RenderRule { kind: "text".into(), with_meta_only: true });
        r
    }

    fn bbcode_open(&self, tag: BbcodeTag, _: Vec<u32>) -> Vec<Token> {
        let mut details = Token::block("bbcode_open", "details", 1);
        if tag.attr("open") == Some("") {
            details.attrs.push(("open".into(), String::new()));
        }
        let mut text = Token::block("text", "", 0);
        text.content = tag.attr("_default").unwrap_or("").to_string();
        if tag.attr("ai") == Some("") {
            details.attr_set("class", "ai-quote");
            text.meta = Some("ai-summary".into());
        }
        vec![details, Token::block("bbcode_open", "summary", 1), text, Token::block("bbcode_close", "summary", -1)]
    }

    fn bbcode_close(&self, _: BbcodeTag, _: Token, _: Vec<Token>) -> CloseResult {
        CloseResult::Append(vec![Token::block("bbcode_close", "details", -1)])
    }

    fn render(&self, _: u32, _: Token, summary: String) -> String {
        let (label, title) = (&self.label, &self.title);
        format!("<span>{summary}</span><span class=\"ai-badge\" data-ai-label=\"{label}\" title=\"{title}\"></span>")
    }
}
