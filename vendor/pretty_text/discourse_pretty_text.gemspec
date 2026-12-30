# frozen_string_literal: true

Gem::Specification.new do |spec|
  spec.name = "discourse_pretty_text"
  spec.version = "0.1.0"
  spec.summary =
    "Discourse's Markdown engine in Rust, as a WebAssembly component and as a Ruby extension"
  spec.authors = ["Civilized Discourse Construction Kit, Inc."]
  spec.license = "GPL-2.0-only"
  spec.required_ruby_version = ">= 4.0"
  spec.files = Dir["lib/**/*", "README.md", "THIRD_PARTY_LICENSES.md"]
end
