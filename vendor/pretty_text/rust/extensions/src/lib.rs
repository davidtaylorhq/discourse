//! The Markdown extensions of the plugins that the engine supports, each ported from the plugin's `discourse-markdown` file.

mod details;
mod local_dates;
mod math;
mod poll;
mod spoiler_alert;

mod prelude {
    pub use pretty_text_engine::ext::{
        BbcodeMode, BbcodeRule, BbcodeTag, BlockMatch, BlockRuleDecl as BlockRule, CloseResult, Extension, InlineMatch, InlineRuleDecl as InlineRule,
        Placement, Plugin, Registration, RenderRuleDecl as RenderRule, Requirements, SettingValue, Settings, TextRuleDecl as TextRule, XLine as Line,
        XToken as Token, data_attributes, get_lines, parse_bbcode_tag, setting,
    };
}

use pretty_text_engine::ext::Factory;

pub static ALL: &[Factory] = &[
    Factory::new::<spoiler_alert::SpoilerAlert>("spoiler-alert"),
    Factory::new::<details::Details>("details"),
    Factory::new::<poll::Poll>("poll"),
    Factory::new::<local_dates::LocalDates>("discourse-local-dates"),
    Factory::new::<math::Math>("discourse-math"),
];

/// The named extensions, in the order given.
pub fn choose<S: AsRef<str>>(names: &[S]) -> Result<Vec<&'static Factory>, String> {
    names.iter().map(|name| ALL.iter().find(|f| f.name == name.as_ref()).ok_or_else(|| format!("no extension named {}", name.as_ref()))).collect()
}
