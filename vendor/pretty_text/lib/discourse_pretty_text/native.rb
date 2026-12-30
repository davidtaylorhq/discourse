# frozen_string_literal: true

module DiscoursePrettyText
  # Cooks in the Ruby process, holding the GVL.
  #
  #   Native.cook(markdown, options_json, post_json, extensions, lookups)
  #
  # - `options_json` is PrettyText's cook options, with `siteSettings`. An engine is kept for each recent value.
  # - `post_json` has the options that belong to one post: `topicId`, `postId`, `userId` and `hashtagUserIds`.
  # - `extensions` names the plugins' Markdown extensions to set up, in order.
  # - `lookups` maps each function name in the `host` interface of rust/wasm/wit/pretty_text.wit to a proc.
  #   Records are hashes with the interface's field names. `cook` raises what a proc raises.
  #
  # Raises `InvalidOptionsError`, `UnsupportedError` or `PanicError`, which are all `Native::Error`s.
  module Native
    abi = RUBY_VERSION[/\A\d+\.\d+/]
    platform = RUBY_PLATFORM.sub(/darwin\d+\z/, "darwin").sub(/-gnu\z/, "")
    directory = File.expand_path("native", __dir__)
    library = "#{directory}/#{abi}/#{platform}/discourse_pretty_text.#{RbConfig::CONFIG["DLEXT"]}"

    if !File.exist?(library)
      built = Dir.glob("*/*", base: directory).sort.map { "Ruby #{it.sub("/", " on ")}" }
      raise LoadError, <<~MESSAGE
        The native Markdown engine isn't built for Ruby #{abi} on #{platform}. It is built for #{built.join(", ")}.
        Set DISCOURSE_PRETTY_TEXT_ENGINE=wasm, or add your platform to vendor/pretty_text/bin/build.
      MESSAGE
    end

    require library
  end
end
