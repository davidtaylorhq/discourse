//! A port of markdown-it 15.0.3, configured the way Discourse core configures it.

pub mod block;
pub mod core;
pub mod inline;
pub mod mdurl;
pub mod renderer;
pub mod ruler;
pub mod token;
pub mod utils;

use crate::linkify::LinkifyIt;
use block::BlockRule;
use inline::{InlineRule, InlineRule2};
use ruler::Ruler;
use std::collections::HashMap;
use token::Token;

pub type CoreRule = fn(&mut core::StateCore);

#[derive(Clone, Debug)]
pub struct Options {
    pub html: bool,
    pub xhtml_out: bool,
    pub breaks: bool,
    pub lang_prefix: String,
    pub linkify: bool,
    pub typographer: bool,
    pub quotes: [String; 4],
    pub max_nesting: i32,
    /// Panics when blocks nest deeper than this. `max_nesting` doesn't count blocks that push no opening token, like a poll in a poll.
    pub max_depth: u32,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            html: false,
            xhtml_out: false,
            breaks: false,
            lang_prefix: "language-".into(),
            linkify: false,
            typographer: false,
            quotes: ["\u{201c}".into(), "\u{201d}".into(), "\u{2018}".into(), "\u{2019}".into()],
            max_nesting: 100,
            max_depth: u32::MAX,
        }
    }
}

/// Limits how much HTML repeated references to the same definitions can add to a post, like `setupLimitReferenceExpansion`.
#[derive(Default)]
pub struct ReferenceBudget {
    remaining: usize,
    /// The cost of each reference used so far.
    used: HashMap<String, usize>,
    pub silent_depth: u32,
    pub in_image_rule: bool,
    pub in_image_alt: bool,
}

const REFERENCE_EXPANSION_BUDGET: usize = 100_000;

/// Per-render environment.
#[derive(Default)]
pub struct Env {
    /// Each definition's address and title, by its normalized label.
    pub references: HashMap<String, (String, String)>,
    pub budget: ReferenceBudget,
    pub discourse: crate::discourse::CookEnv,
}

impl Env {
    pub fn start_reference_budget(&mut self, src: &str) {
        self.budget = ReferenceBudget { remaining: utils::js_len(src).max(REFERENCE_EXPANSION_BUDGET), ..Default::default() };
    }

    pub fn reference(&mut self, label: &str) -> Option<(String, String)> {
        let found = self.references.get(label)?;
        let budget = &mut self.budget;
        if !budget.in_image_alt {
            let used = budget.used.get(label).copied();
            if used.is_some_and(|cost| cost > budget.remaining) {
                return None;
            }
            if budget.silent_depth == 0 {
                let cost = used.unwrap_or_else(|| [&found.0, &found.1].iter().map(|s| utils::js_len(&utils::escape_html(s))).sum());
                budget.used.insert(label.to_string(), cost);
                budget.remaining = budget.remaining.saturating_sub(cost);
            }
        }
        Some(found.clone())
    }
}

pub struct MarkdownIt {
    pub options: Options,
    pub core_rules: Ruler<CoreRule>,
    pub block_rules: Ruler<BlockRule>,
    pub inline_rules: Ruler<InlineRule>,
    pub inline_rules2: Ruler<InlineRule2>,
    pub linkify: LinkifyIt,
    /// `md.options.discourse`, plus the bbcode and text-post-process rulers.
    pub discourse: crate::discourse::EngineConfig,
    pub ext: crate::ext::Extensions,
}

impl MarkdownIt {
    pub fn new(options: Options, discourse: crate::discourse::EngineConfig) -> MarkdownIt {
        let mut md = MarkdownIt {
            options,
            core_rules: Ruler::default(),
            block_rules: Ruler::default(),
            inline_rules: Ruler::default(),
            inline_rules2: Ruler::default(),
            linkify: LinkifyIt::new(),
            discourse,
            ext: Default::default(),
        };
        for (n, f) in [
            ("normalize", core::normalize as CoreRule),
            ("block", core::block),
            ("strip_references", core::strip_references),
            ("inline", core::inline),
            ("linkify", core::linkify),
            ("replacements", core::replacements),
            ("smartquotes", core::smartquotes),
            ("text_join", core::text_join),
        ] {
            md.core_rules.push(n, f, &[]);
        }
        let pr: &[&str] = &["paragraph", "reference"];
        let prbl: &[&str] = &["paragraph", "reference", "blockquote", "list"];
        let prb: &[&str] = &["paragraph", "reference", "blockquote"];
        md.block_rules.push("table", block::table, pr);
        md.block_rules.push("code", block::code, &[]);
        md.block_rules.push("fence", block::fence, prbl);
        md.block_rules.push("blockquote", block::blockquote, prbl);
        md.block_rules.push("hr", block::hr, prbl);
        md.block_rules.push("list", block::list, prb);
        md.block_rules.push("reference", block::reference, &[]);
        md.block_rules.push("html_block", block::html_block, prb);
        md.block_rules.push("heading", block::heading, prb);
        md.block_rules.push("lheading", block::lheading, &[]);
        md.block_rules.push("paragraph", block::paragraph, &[]);
        for (n, f) in [
            ("text", inline::text as InlineRule),
            ("linkify", inline::linkify),
            ("newline", inline::newline),
            ("escape", inline::escape),
            ("backticks", inline::backtick),
            ("strikethrough", inline::strikethrough_tokenize),
            ("emphasis", inline::emphasis_tokenize),
            ("link", inline::link),
            ("image", inline::image),
            ("autolink", inline::autolink),
            ("html_inline", inline::html_inline),
            ("entity", inline::entity),
        ] {
            md.inline_rules.push(n, f, &[]);
        }
        for (n, f) in [
            ("balance_pairs", inline::balance_pairs as InlineRule2),
            ("strikethrough", inline::strikethrough_post_process),
            ("emphasis", inline::emphasis_post_process),
            ("fragments_join", inline::fragments_join),
        ] {
            md.inline_rules2.push(n, f, &[]);
        }
        md
    }

    /// Switches to the rules of markdown-it's "zero" preset, then enables `rules` in every chain.
    pub fn zero(&mut self, rules: &[String]) {
        self.options.max_nesting = 20;
        self.core_rules.enable_only(&["normalize", "block", "strip_references", "inline", "text_join"], rules);
        self.block_rules.enable_only(&["paragraph"], rules);
        self.inline_rules.enable_only(&["text"], rules);
        self.inline_rules2.enable_only(&["balance_pairs", "fragments_join"], rules);
    }

    pub fn validate_link(&self, url: &str) -> bool {
        let s = utils::js_trim(url).to_lowercase();
        let bad = ["vbscript:", "javascript:", "file:", "data:"].iter().any(|p| s.starts_with(p));
        if bad {
            return ["data:image/gif;", "data:image/png;", "data:image/jpeg;", "data:image/webp;"].iter().any(|p| s.starts_with(p));
        }
        true
    }

    pub fn normalize_link(&self, url: &str) -> String {
        let mut p = mdurl::parse(url);
        if let Some(h) = p.hostname.as_ref().filter(|h| !h.is_empty()) {
            let proto_ok = match &p.protocol {
                None => true,
                Some(pr) => pr.is_empty() || ["http:", "https:", "mailto:"].contains(&pr.as_str()),
            };
            if proto_ok {
                if let Some(a) = mdurl::to_ascii(h) {
                    p.hostname = Some(a);
                }
            }
        }
        for f in [&mut p.auth, &mut p.hostname, &mut p.pathname, &mut p.search, &mut p.hash] {
            if let Some(v) = f.as_mut().filter(|v| !v.is_empty()) {
                *v = mdurl::encode(v);
            }
        }
        mdurl::format(&p)
    }

    pub fn normalize_link_text(&self, url: &str) -> String {
        let mut p = mdurl::parse(url);
        if let Some(h) = p.hostname.as_ref().filter(|h| !h.is_empty()) {
            let proto_ok = match &p.protocol {
                None => true,
                Some(pr) => pr.is_empty() || ["http:", "https:", "mailto:"].contains(&pr.as_str()),
            };
            if proto_ok {
                if let Some(a) = mdurl::to_unicode(h) {
                    p.hostname = Some(a);
                }
            }
        }
        // Discourse sets `mdurl.decode.defaultChars` to ";/?:@&=+$,# ".
        mdurl::decode(&mdurl::format(&p), ";/?:@&=+$,# %")
    }

    pub fn parse(&self, src: &str, env: &mut Env) -> Vec<Token> {
        let mut state = core::StateCore { src: src.to_string(), tokens: Vec::new(), md: self, env, inline_mode: false };
        for r in self.core_rules.get_rules("") {
            match *r {
                ruler::Rule::Native(f) => f(&mut state),
                ruler::Rule::Ext(_) => unreachable!("extensions have no core rules"),
            }
        }
        state.tokens
    }

    pub fn render(&self, src: &str, env: &mut Env) -> String {
        let mut tokens = self.parse(src, env);
        renderer::render(self, &mut tokens, env)
    }
}
