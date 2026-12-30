# frozen_string_literal: true

# Discourse's Markdown engine, ported to Rust. README.md describes both builds of it.
module DiscoursePrettyText
  # The component whose interface is in rust/wasm/wit/pretty_text.wit.
  WASM_PATH = File.expand_path("discourse_pretty_text/engine.wasm", __dir__)
  # The Unicode emoji map that both builds start with, as `Emoji.unicode_replacements_json` writes it.
  EMOJI_PATH = File.expand_path("../rust/wasm/warmup/emoji.json", __dir__)

  autoload :Native, "#{__dir__}/discourse_pretty_text/native"
end
