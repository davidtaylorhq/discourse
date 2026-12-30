//! plugins/spoiler-alert/assets/javascripts/lib/discourse-markdown/spoiler-alert.js

use crate::prelude::*;

pub struct SpoilerAlert {
    enabled: bool,
}

impl Extension for SpoilerAlert {
    const REQUIREMENTS: Requirements = Requirements { settings: &["spoiler_enabled"], translations: &[] };

    fn new(settings: Settings, _: Vec<String>) -> SpoilerAlert {
        SpoilerAlert { enabled: setting(&settings, "spoiler_enabled").truthy() }
    }
}

impl Plugin for SpoilerAlert {
    fn register(&self) -> Registration {
        let mut r = Registration::new("spoiler-alert", self.enabled).allow(&["span.spoiler", "div.spoiler"]);
        r.bbcode.push(BbcodeRule::new("spoiler", false, BbcodeMode::Wrap("span.spoiler".into())));
        r.bbcode.push(BbcodeRule::new("spoiler", true, BbcodeMode::Wrap("div.spoiler".into())));
        r
    }
}
