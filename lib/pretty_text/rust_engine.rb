# frozen_string_literal: true

module PrettyText
  # What the two builds of the Rust Markdown engine in vendor/pretty_text share.
  # `boot` runs once, before the server forks.
  class RustEngine
    # The Markdown extensions that are ported to Rust, by plugin name.
    EXTENSIONS = {
      "discourse-details" => "details",
      "discourse-local-dates" => "discourse-local-dates",
      "discourse-math" => "discourse-math",
      "poll" => "poll",
      "spoiler-alert" => "spoiler-alert",
    }.freeze

    class Error < StandardError
    end

    class UnsupportedPluginError < Error
    end

    class UnsupportedOptionsError < Error
    end

    # nil means the JavaScript engine.
    def self.from_env
      case name = ENV.fetch("DISCOURSE_PRETTY_TEXT_ENGINE", "wasm")
      when nil, "", "mini_racer"
        nil
      when "wasm"
        WasmEngine.new
      when "native"
        NativeEngine.new
      else
        raise ArgumentError,
              "DISCOURSE_PRETTY_TEXT_ENGINE must be mini_racer, wasm or native, not #{name.inspect}"
      end
    end

    def self.check_plugins!
      problems = unsupported_plugins
      return if problems.empty?
      raise UnsupportedPluginError, <<~MESSAGE
        DISCOURSE_PRETTY_TEXT_ENGINE=#{ENV["DISCOURSE_PRETTY_TEXT_ENGINE"]} can't run Markdown extensions written in JavaScript, but these add some:
        #{problems.map { "- #{it}" }.join("\n")}
        Remove them, or use DISCOURSE_PRETTY_TEXT_ENGINE=mini_racer.
      MESSAGE
    end

    def self.unsupported_plugins
      plugins = Discourse.plugins.reject { EXTENSIONS.key?(it.name) }
      problems =
        plugins
          .select do |plugin|
            Dir.glob("#{plugin.directory}/assets/javascripts/**/discourse-markdown/**/*.js").any?
          end
          .map { "plugin #{it.name}" }

      ported_assets = (Discourse.plugins - plugins).flat_map { |plugin| plugin.assets.map(&:first) }
      vendored =
        DiscoursePluginRegistry.vendored_core_pretty_text.to_a +
          DiscoursePluginRegistry.vendored_pretty_text.to_a
      problems.concat((vendored - ported_assets).map { "script #{it}" })

      problems.concat(
        Array(DiscourseEvent.events[:markdown_context]).map do |listener|
          "`:markdown_context` listener at #{listener.source_location.join(":")}"
        end,
      )
    end

    def boot
      self.class.check_plugins!
      require "discourse_pretty_text"
    end

    # Fills what the forked workers can share.
    def warm_up
      PrettyText.cook("warm up https://www.discourse.org")
    end

    # In the order that the JavaScript engine loads them.
    def extensions
      Discourse.plugins.filter_map { EXTENSIONS[it.name] }
    end

    private

    # The `host` interface of vendor/pretty_text/rust/wasm/wit/pretty_text.wit.
    def lookups
      helpers = PrettyText::Helpers
      {
        "translate" => ->(key) do
          text = helpers.t(key, nil)
          # The interface has no count, so plural texts take the form for zero.
          text = helpers.t(key, { count: 0 }) if text.is_a?(Hash)
          text.to_s
        end,
        "avatar-template" => ->(username) { helpers.avatar_template(username).to_s },
        "lookup-primary-user-group" => ->(username) do
          helpers.lookup_primary_user_group(username).to_s
        end,
        "format-username" => ->(username) { helpers.format_username(username).to_s },
        "lookup-upload-urls" => ->(urls) do
          helpers
            .lookup_upload_urls(urls)
            .map do |short_url, upload|
              {
                "short-url" => short_url,
                "url" => upload[:url].to_s,
                "short-path" => upload[:short_path].to_s,
                "base62-sha1" => upload[:base62_sha1].to_s,
              }
            end
        end,
        "get-topic-info" => ->(topic_id) do
          info = helpers.get_topic_info(topic_id)
          { "title" => info[:title].to_s, "href" => info[:href].to_s } if info
        end,
        "hashtag-lookup" => ->(slug, user_ids, types) do
          found = helpers.hashtag_lookup(slug, user_ids.presence, types)
          hashtag(found.to_h.symbolize_keys) if found
        end,
        "random-u64" => -> { Random.bytes(8).unpack1("Q<") },
      }
    end

    def hashtag(found)
      {
        "relative-url" => found[:relative_url].to_s,
        "kind" => found[:type].to_s,
        "slug" => found[:slug].to_s,
        "id" => found[:id].to_s,
        "reference" => found[:ref].to_s,
        "text" => found[:text].to_s,
        "style-type" => found[:style_type]&.to_s,
        "icon" => found[:icon]&.to_s,
        "emoji" => found[:emoji]&.to_s,
      }
    end
  end
end
