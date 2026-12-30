# frozen_string_literal: true

module PrettyText
  # Cooks with the Rust engine as a Ruby extension. It is in the Ruby process, so nothing limits a cook's time or memory.
  class NativeEngine < RustEngine
    # The extension keeps engines by their options, so these are passed on their own.
    POST_OPTIONS = %i[topicId postId userId hashtagUserIds].freeze

    def boot
      super
      @lookups = lookups.freeze
      DiscoursePrettyText::Native.emoji_unicode_replacements = Emoji.unicode_replacements_json
    end

    def cook(text, options)
      native = DiscoursePrettyText::Native
      native.cook(
        text.to_s,
        options.except(*POST_OPTIONS).to_json,
        options.slice(*POST_OPTIONS).to_json,
        extensions,
        @lookups,
      )
    rescue native::InvalidOptionsError => e
      raise ArgumentError, "invalid cook options: #{e.message}"
    rescue native::UnsupportedError => e
      raise UnsupportedOptionsError, e.message
    rescue native::Error => e
      raise Error, e.message
    end
  end
end
