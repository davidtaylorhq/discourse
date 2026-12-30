//! Markdown extensions: the interface that a plugin's Markdown rules are written against, and the hook points that call them.
//!
//! An extension is configured once per engine and gets copies of the state it needs, so it never calls back into the engine.

mod sdk;

pub use sdk::*;

use crate::discourse::bbcode::{self, BBTag};
use crate::mdit::block::StateBlock;
use crate::mdit::inline::StateInline;
use crate::mdit::token::Token;
use crate::mdit::MarkdownIt;
use serde_json::Value;

#[derive(Clone, Debug, Default)]
pub struct XToken {
    pub kind: String,
    pub tag: String,
    pub nesting: i8,
    pub attrs: Vec<(String, String)>,
    pub content: String,
    pub markup: String,
    pub info: String,
    pub meta: Option<String>,
    pub block: bool,
    pub hidden: bool,
    pub origin: Option<u32>,
}

#[derive(Clone, Debug, Default)]
pub struct BbcodeTag {
    pub tag: String,
    pub attrs: Vec<(String, String)>,
}

#[derive(Clone, Debug)]
pub enum Placement {
    Push,
    Before(String),
    After(String),
}

#[derive(Clone, Debug)]
pub enum SettingValue {
    Boolean(bool),
    Integer(i64),
    Text(String),
    None,
}

#[derive(Clone, Debug)]
pub enum BbcodeMode {
    Wrap(String),
    Hooks(bool),
    Replace,
}

#[derive(Clone, Debug)]
pub struct BbcodeRule {
    pub tag: String,
    pub block: bool,
    pub mode: BbcodeMode,
    pub track: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct InlineRuleDecl {
    pub name: String,
    pub placement: Placement,
    pub triggers: String,
}

#[derive(Clone, Debug)]
pub struct BlockRuleDecl {
    pub name: String,
    pub placement: Placement,
    pub alt: Vec<String>,
    pub triggers: String,
}

#[derive(Clone, Debug)]
pub struct TextRuleDecl {
    pub name: String,
    pub pattern: String,
}

#[derive(Clone, Debug)]
pub struct RenderRuleDecl {
    pub kind: String,
    pub with_meta_only: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Registration {
    pub feature: String,
    pub enabled: bool,
    pub allow_list: Vec<String>,
    pub bbcode: Vec<BbcodeRule>,
    pub inline_rules: Vec<InlineRuleDecl>,
    pub block_rules: Vec<BlockRuleDecl>,
    pub text_rules: Vec<TextRuleDecl>,
    pub render_rules: Vec<RenderRuleDecl>,
}

pub struct InlineMatch {
    pub end: usize,
    pub tokens: Vec<XToken>,
}

pub struct BlockMatch {
    pub next_line: u32,
    pub tokens: Vec<XToken>,
}

pub enum CloseResult {
    Append(Vec<XToken>),
    Replace(Vec<XToken>),
}

/// A source line handed to a block rule.
#[derive(Clone, Debug)]
pub struct XLine {
    pub raw: String,
    pub shift: u32,
    pub indent: i32,
    pub bs_count: i32,
}

/// An extension configured for one engine.
pub trait Plugin: Send + Sync {
    fn register(&self) -> Registration;
    /// An error asks for a longer part of the source, when `partial` says there is one.
    fn inline(&self, _rule: u32, _src: &str, _pos: usize, _pos_max: usize, _partial: bool, _silent: bool) -> Result<Option<InlineMatch>, ()> {
        Ok(None)
    }
    /// An error asks for more lines, when `partial` says there are any.
    fn block(&self, _rule: u32, _start_line: u32, _lines: &[XLine], _blk_indent: i32, _partial: bool, _silent: bool) -> Result<Option<BlockMatch>, ()> {
        Ok(None)
    }
    fn text(&self, _rule: u32, _matched: &str) -> Vec<XToken> {
        Vec::new()
    }
    fn render(&self, _rule: u32, _token: XToken, default_html: String) -> String {
        default_html
    }
    fn bbcode_open(&self, _tag: BbcodeTag, _counts: Vec<u32>) -> Vec<XToken> {
        Vec::new()
    }
    fn bbcode_close(&self, _tag: BbcodeTag, _opener: XToken, _following: Vec<XToken>) -> CloseResult {
        CloseResult::Append(Vec::new())
    }
    fn bbcode_replace(&self, _tag: BbcodeTag, _content: &str) -> Option<Vec<XToken>> {
        None
    }
}

/// The site settings and translations an extension reads.
#[derive(Clone, Debug, Default)]
pub struct Requirements {
    pub settings: &'static [&'static str],
    pub translations: &'static [&'static str],
}

pub type Settings = Vec<(&'static str, SettingValue)>;

pub trait Extension: Plugin + Sized + 'static {
    const REQUIREMENTS: Requirements;
    /// `translations` has the texts in the order `REQUIREMENTS` names them.
    fn new(settings: Settings, translations: Vec<String>) -> Self;
}

/// Makes an extension's `Plugin` for each engine.
pub struct Factory {
    pub name: &'static str,
    requirements: Requirements,
    configure: fn(Settings, Vec<String>) -> Box<dyn Plugin>,
}

impl Factory {
    pub const fn new<E: Extension>(name: &'static str) -> Factory {
        Factory { name, requirements: E::REQUIREMENTS, configure: |settings, translations| Box::new(E::new(settings, translations)) }
    }
}

// ------------------------------------------------------------ registry

struct Triggers {
    ascii: [bool; 128],
    other: Vec<char>,
}

impl Triggers {
    fn new(s: &str) -> Triggers {
        let mut t = Triggers { ascii: [false; 128], other: Vec::new() };
        for c in s.chars() {
            if (c as u32) < 128 {
                t.ascii[c as usize] = true;
            } else {
                t.other.push(c);
            }
        }
        t
    }

    #[inline]
    fn hit(&self, src: &str, pos: usize) -> bool {
        match src.as_bytes().get(pos) {
            Some(&b) if b < 128 => self.ascii[b as usize],
            Some(_) => !self.other.is_empty() && src[pos..].chars().next().is_some_and(|c| self.other.contains(&c)),
            None => false,
        }
    }
}

struct RuleRef {
    plugin: u16,
    rule: u32,
}

struct TriggeredRule {
    r: RuleRef,
    triggers: Triggers,
}

pub struct TextRule {
    plugin: u16,
    rule: u32,
    pub re: regex::Regex,
}

struct RenderRule {
    kind: String,
    r: RuleRef,
    with_meta_only: bool,
}

pub enum BbKind {
    Wrap(String),
    Hooks { plugin: u16, following: bool, track: Vec<String> },
    Replace(u16),
}

/// Extension rules installed in one engine.
#[derive(Default)]
pub struct Extensions {
    plugins: Vec<Box<dyn Plugin>>,
    inline: Vec<TriggeredRule>,
    block: Vec<TriggeredRule>,
    pub text: Vec<TextRule>,
    render: Vec<RenderRule>,
    bb_block: Vec<(String, BbKind)>,
    bb_inline: Vec<(String, BbKind)>,
    pub allow_list: Vec<String>,
}

fn place(p: &Placement) -> (Option<&str>, Option<&str>) {
    match p {
        Placement::Push => (None, None),
        Placement::Before(n) => (Some(n), None),
        Placement::After(n) => (None, Some(n)),
    }
}

fn read_setting(ss: &Value, name: &str) -> SettingValue {
    match ss.get(name) {
        Some(Value::Bool(b)) => SettingValue::Boolean(*b),
        Some(Value::Number(n)) => match n.as_i64() {
            Some(i) => SettingValue::Integer(i),
            None => SettingValue::Text(n.to_string()),
        },
        Some(Value::String(s)) => SettingValue::Text(s.clone()),
        _ => SettingValue::None,
    }
}

/// Configures each extension for these site settings and installs its rules, in order.
pub fn install(md: &mut MarkdownIt, factories: &[&Factory], site_settings: &Value) -> Result<(), String> {
    for f in factories {
        let settings = f.requirements.settings.iter().map(|&n| (n, read_setting(site_settings, n))).collect();
        let translations = f.requirements.translations.iter().map(|k| md.discourse.host.t(k)).collect();
        let plugin = (f.configure)(settings, translations);
        let reg = plugin.register();
        if !md.discourse.features.extension(&reg.feature, reg.enabled)? {
            continue;
        }
        let pi = md.ext.plugins.len() as u16;
        md.ext.plugins.push(plugin);
        md.ext.allow_list.extend(reg.allow_list);
        for rule in reg.bbcode {
            let kind = match rule.mode {
                BbcodeMode::Wrap(w) => BbKind::Wrap(w),
                BbcodeMode::Hooks(following) if rule.block => BbKind::Hooks { plugin: pi, following, track: rule.track },
                BbcodeMode::Hooks(_) => return Err(format!("{}: inline bbcode [{}] cannot use hooks", f.name, rule.tag)),
                BbcodeMode::Replace => BbKind::Replace(pi),
            };
            let list = if rule.block { &mut md.ext.bb_block } else { &mut md.ext.bb_inline };
            list.push((rule.tag.to_lowercase(), kind));
        }
        for (i, r) in reg.inline_rules.into_iter().enumerate() {
            let id = md.ext.inline.len() as u32;
            md.ext.inline.push(TriggeredRule { r: RuleRef { plugin: pi, rule: i as u32 }, triggers: Triggers::new(&r.triggers) });
            let (b, a) = place(&r.placement);
            md.inline_rules.insert_ext(r.name, id, b, a, &[])?;
        }
        for (i, r) in reg.block_rules.into_iter().enumerate() {
            let id = md.ext.block.len() as u32;
            md.ext.block.push(TriggeredRule { r: RuleRef { plugin: pi, rule: i as u32 }, triggers: Triggers::new(&r.triggers) });
            let (b, a) = place(&r.placement);
            md.block_rules.insert_ext(r.name, id, b, a, &r.alt)?;
        }
        for (i, r) in reg.text_rules.into_iter().enumerate() {
            let re = compile(&r.pattern).map_err(|e| format!("{}: text rule {}: {e}", f.name, r.name))?;
            md.ext.text.push(TextRule { plugin: pi, rule: i as u32, re });
        }
        for (i, r) in reg.render_rules.into_iter().enumerate() {
            md.ext.render.push(RenderRule { kind: r.kind, r: RuleRef { plugin: pi, rule: i as u32 }, with_meta_only: r.with_meta_only });
        }
    }
    Ok(())
}

/// Compiled text-rule patterns, shared by every engine.
fn compile(pattern: &str) -> Result<regex::Regex, regex::Error> {
    static CACHE: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<String, regex::Regex>>> = std::sync::LazyLock::new(Default::default);
    let mut c = CACHE.lock().unwrap_or_else(|p| p.into_inner());
    if let Some(r) = c.get(pattern) {
        return Ok(r.clone());
    }
    let r = regex::Regex::new(&js_regex(pattern))?;
    c.insert(pattern.to_string(), r.clone());
    Ok(r)
}

/// Rewrites the JavaScript-only parts of a simple pattern: `.` stops at every JS line terminator.
fn js_regex(p: &str) -> String {
    let mut out = String::new();
    let mut in_class = false;
    let mut chars = p.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                out.push(c);
                if let Some(n) = chars.next() {
                    out.push(n);
                }
            }
            '[' if !in_class => {
                in_class = true;
                out.push(c);
            }
            ']' if in_class => {
                in_class = false;
                out.push(c);
            }
            '.' if !in_class => out.push_str(r"[^\n\r\u{2028}\u{2029}]"),
            _ => out.push(c),
        }
    }
    out
}

// ------------------------------------------------------------ token conversion

fn to_token(x: XToken, plugin: u16, base: Option<Token>) -> Token {
    let mut t = base.unwrap_or_default();
    t.ttype = x.kind.into();
    t.tag = x.tag.into();
    t.nesting = x.nesting;
    t.attrs = x.attrs.into_iter().map(|(k, v)| (k.into(), v)).collect();
    t.content = x.content;
    t.markup = x.markup;
    t.info = x.info;
    t.block = x.block;
    t.hidden = x.hidden;
    match x.meta {
        Some(m) => t.ext_meta = Some(Box::new((plugin, m))),
        None => {
            if t.ext_meta.as_ref().is_some_and(|m| m.0 == plugin) {
                t.ext_meta = None;
            }
        }
    }
    t
}

fn from_token(t: &Token, plugin: u16, origin: Option<u32>) -> XToken {
    XToken {
        kind: t.ttype.to_string(),
        tag: t.tag.to_string(),
        nesting: t.nesting,
        attrs: t.attrs.iter().map(|(k, v)| (k.to_string(), v.clone())).collect(),
        content: t.content.clone(),
        markup: t.markup.clone(),
        info: t.info.clone(),
        meta: t.ext_meta.as_ref().filter(|m| m.0 == plugin).map(|m| m.1.clone()),
        block: t.block,
        hidden: t.hidden,
        origin,
    }
}

fn tag_of(b: &BBTag) -> BbcodeTag {
    BbcodeTag { tag: b.tag.clone(), attrs: b.attrs.clone() }
}

/// StateBlock.push that keeps the token's own `block` flag.
fn push_block(state: &mut StateBlock, mut t: Token) {
    if t.nesting < 0 {
        state.level -= 1;
    }
    t.level = state.level;
    if t.nesting > 0 {
        state.level += 1;
    }
    state.tokens.push(t);
}

// ------------------------------------------------------------ hook points

const INLINE_LOOK_BEHIND: usize = 16;
/// Bytes of source, and lines, in the first call to a rule.
const INLINE_PART: usize = 512;
const BLOCK_PART: usize = 4;

fn floor_boundary(s: &str, mut i: usize) -> usize {
    i = i.min(s.len());
    while !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

pub fn run_inline(state: &mut StateInline, id: u32, silent: bool) -> bool {
    let md = state.md;
    let r = &md.ext.inline[id as usize];
    if !r.triggers.hit(state.src, state.pos) {
        return false;
    }
    let plugin = &md.ext.plugins[r.r.plugin as usize];
    // Rules get copies, so a call gets a small part of the source and more of it only on request.
    let start = floor_boundary(state.src, state.pos.saturating_sub(INLINE_LOOK_BEHIND));
    let mut size = INLINE_PART;
    let m = loop {
        let cut = floor_boundary(state.src, state.pos + size);
        let partial = cut < state.pos_max;
        let (max, stop) = if partial { (cut, cut) } else { (state.pos_max, floor_boundary(state.src, state.pos_max + INLINE_LOOK_BEHIND)) };
        match plugin.inline(r.r.rule, &state.src[start..stop], state.pos - start, max - start, partial, silent) {
            Ok(m) => break m,
            Err(()) if partial => size *= 4,
            Err(()) => break None,
        }
    };
    let Some(m) = m else { return false };
    let end = start + m.end;
    if end <= state.pos || end > state.pos_max || !state.src.is_char_boundary(end) {
        return false;
    }
    if !silent {
        for x in m.tokens {
            state.push_token(to_token(x, r.r.plugin, None));
        }
    }
    state.pos = end;
    true
}

pub fn run_block(state: &mut StateBlock, id: u32, start_line: usize, end_line: usize, silent: bool) -> bool {
    let md = state.md;
    let r = &md.ext.block[id as usize];
    let start = state.b_marks[start_line] + state.t_shift[start_line];
    if start >= state.e_marks[start_line] || !r.triggers.hit(state.src, start) {
        return false;
    }
    let len = state.src.len();
    let line = |n: usize| XLine {
        raw: state.src[state.b_marks[n]..(state.e_marks[n] + 1).min(len).max(state.b_marks[n])].to_string(),
        shift: state.t_shift[n] as u32,
        indent: state.s_count[n],
        bs_count: state.bs_count[n],
    };
    let last = end_line.min(state.b_marks.len());
    let mut count = BLOCK_PART;
    let res = loop {
        let stop = last.min(start_line + count);
        let partial = stop < last;
        let lines: Vec<XLine> = (start_line..stop).map(line).collect();
        match md.ext.plugins[r.r.plugin as usize].block(r.r.rule, start_line as u32, &lines, state.blk_indent, partial, silent) {
            Ok(m) => break m,
            Err(()) if partial => count *= 4,
            Err(()) => break None,
        }
    };
    let Some(m) = res else { return false };
    let next = m.next_line as usize;
    if next <= start_line || next > end_line {
        return false;
    }
    if !silent {
        for x in m.tokens {
            push_block(state, to_token(x, r.r.plugin, None));
        }
    }
    state.line = next;
    true
}

pub fn text_match(md: &MarkdownIt, rule: usize, matched: &str, out: &mut Vec<Token>) {
    let r = &md.ext.text[rule];
    for x in md.ext.plugins[r.plugin as usize].text(r.rule, matched) {
        out.push(to_token(x, r.plugin, None));
    }
}

/// Whether any extension renderer applies to tokens of this kind.
#[inline]
pub fn renders(md: &MarkdownIt, kind: &str) -> bool {
    !md.ext.render.is_empty() && md.ext.render.iter().any(|r| r.kind == kind)
}

/// Runs the renderer overrides for `t`, in registration order, over the default HTML.
pub fn render(md: &MarkdownIt, t: &Token, default_html: String) -> String {
    let mut html = default_html;
    for r in md.ext.render.iter().filter(|r| r.kind == *t.ttype) {
        let own_meta = t.ext_meta.as_ref().is_some_and(|m| m.0 == r.r.plugin);
        if r.with_meta_only && !own_meta {
            continue;
        }
        html = md.ext.plugins[r.r.plugin as usize].render(r.r.rule, from_token(t, r.r.plugin, None), html);
    }
    html
}

pub fn bb_block_rule<'a>(md: &'a MarkdownIt, tag: &str) -> Option<&'a BbKind> {
    md.ext.bb_block.iter().find(|(t, _)| t == tag).map(|(_, k)| k)
}

pub fn bb_inline_rule<'a>(md: &'a MarkdownIt, tag: &str) -> Option<&'a BbKind> {
    md.ext.bb_inline.iter().find(|(t, _)| t == tag).map(|(_, k)| k)
}

fn count_kind(tokens: &[Token], kind: &str) -> u32 {
    tokens.iter().filter(|t| t.ttype == kind).count() as u32
}

/// Kept out of line: inlined, its locals would take stack in every nested block.
#[inline(never)]
pub fn bb_open(state: &mut StateBlock, plugin: u16, info: &BBTag, track: &[String]) {
    let md = state.md;
    let counts = track
        .iter()
        .map(|k| {
            let (seen, count) = state.token_counts.entry(k.clone()).or_default();
            *count += count_kind(&state.tokens[*seen..], k);
            *seen = state.tokens.len();
            *count
        })
        .collect();
    let tokens = md.ext.plugins[plugin as usize].bbcode_open(tag_of(info), counts);
    for x in tokens {
        push_block(state, to_token(x, plugin, None));
    }
}

/// Kept out of line: inlined, its locals would take stack in every nested block.
#[inline(never)]
pub fn bb_close(state: &mut StateBlock, plugin: u16, info: &BBTag, opener: usize, following: bool) {
    let md = state.md;
    let res = {
        // The next `[poll]` can close the same opener again, so copying its attributes every time would add up.
        let attrs = std::mem::take(&mut state.tokens[opener].attrs);
        let op = from_token(&state.tokens[opener], plugin, Some(opener as u32));
        state.tokens[opener].attrs = attrs;
        let rest = if following {
            state.tokens[opener + 1..].iter().enumerate().map(|(i, t)| from_token(t, plugin, Some((opener + 1 + i) as u32))).collect()
        } else {
            Vec::new()
        };
        md.ext.plugins[plugin as usize].bbcode_close(tag_of(info), op, rest)
    };
    match res {
        CloseResult::Append(ts) => {
            for x in ts {
                push_block(state, to_token(x, plugin, None));
            }
        }
        CloseResult::Replace(ts) => {
            state.level = state.tokens[opener].level;
            for (kind, (seen, count)) in state.token_counts.iter_mut().filter(|(_, (seen, _))| *seen > opener) {
                *count -= count_kind(&state.tokens[opener..*seen], kind);
                *seen = opener;
            }
            let mut old: Vec<Option<Token>> = state.tokens.drain(opener..).map(Some).collect();
            for x in ts {
                let index = x.origin.and_then(|o| (o as usize).checked_sub(opener));
                let mut base = index.and_then(|i| old.get_mut(i)).and_then(|t| t.take());
                let kept = base.as_mut().filter(|_| index == Some(0)).map(|t| std::mem::take(&mut t.attrs));
                let mut t = to_token(x, plugin, base);
                if let Some(mut attrs) = kept {
                    attrs.append(&mut t.attrs);
                    t.attrs = attrs;
                }
                push_block(state, t);
            }
        }
    }
}

pub fn bb_replace(md: &MarkdownIt, plugin: u16, info: &BBTag, content: &str) -> Option<Vec<Token>> {
    let ts = md.ext.plugins[plugin as usize].bbcode_replace(tag_of(info), content)?;
    Some(ts.into_iter().map(|x| to_token(x, plugin, None)).collect())
}

// ------------------------------------------------------------ host functions

pub fn parse_bbcode_tag(text: &str) -> Option<BbcodeTag> {
    bbcode::parse_bbcode_tag(text, 0, text.len(), false).filter(|t| !t.closing).map(|t| tag_of(&t))
}

pub fn data_attributes(attrs: &[(String, String)], default_name: Option<&str>) -> Vec<(String, String)> {
    let mut t = Token::default();
    bbcode::apply_data_attributes(&mut t, attrs, default_name);
    t.attrs.into_iter().map(|(k, v)| (k.to_string(), v)).collect()
}
