# frozen_string_literal: true

# Run `ruby vendor/pretty_text/test/native_test.rb`. It needs the minitest gem.

require "json"
require "minitest/autorun"
require_relative "../lib/discourse_pretty_text"

class NativeTest < Minitest::Test
  Native = DiscoursePrettyText::Native
  FIXTURES = File.expand_path("../rust/fixtures", __dir__)
  OPTIONS =
    JSON.parse(File.read("#{FIXTURES}/options.json")).merge(
      "siteSettings" => JSON.parse(File.read("#{FIXTURES}/settings.json")),
    )
  EXTENSIONS = Native.extensions
  HASHTAG = {
    "relative-url" => "/c/support",
    "kind" => "category",
    "slug" => "support",
    "id" => "1",
    "reference" => "support",
    "text" => "Support",
    "style-type" => nil,
    "icon" => "folder",
    "emoji" => nil,
  }.freeze

  def lookups(overrides = {})
    {
      "translate" => ->(key) { "t:#{key}" },
      "avatar-template" => ->(username) { "/avatar/#{username}/{size}.png" },
      "lookup-primary-user-group" => ->(username) { "" },
      "format-username" => ->(username) { username },
      "lookup-upload-urls" => ->(urls) { [] },
      "get-topic-info" => ->(id) { { "title" => "Topic #{id}", "href" => "/t/#{id}" } },
      "hashtag-lookup" => ->(slug, user_ids, types) { HASHTAG if slug == "support" },
      "random-u64" => -> { Random.bytes(8).unpack1("Q<") },
    }.merge(overrides)
  end

  def cook(markdown, options: OPTIONS, post: { topicId: 1 }, **overrides)
    Native.cook(
      markdown,
      options.to_json,
      post.to_json,
      EXTENSIONS,
      lookups(overrides.transform_keys { |k| k.to_s.tr("_", "-") }),
    )
  end

  def setup
    Native.clear_engines
  end

  QUOTE = "[quote=\"alice, post:1, topic:7\"]\nhi\n[/quote]"

  def test_cooks_with_lookups_and_extensions
    html = cook("**hi** #support\n\n#{QUOTE}\n\n[poll]\n* a\n* b\n[/poll]\n\n[date=2026-12-17]")
    assert_includes html, "<strong>hi</strong>"
    assert_includes html, "hashtag-cooked"
    assert_includes html, "Topic 7"
    assert_includes html, "t:poll.voters"
    assert_includes html, "discourse-local-date"
  end

  def test_an_exception_in_a_lookup_is_raised_as_it_is
    error = Class.new(StandardError)
    raised = assert_raises(error) { cook(QUOTE, avatar_template: ->(_) { raise error, "boom" }) }
    assert_equal "boom", raised.message
    assert_equal :out, catch(:done) { cook(QUOTE, avatar_template: ->(_) { throw :done, :out }) }
    assert_includes cook(QUOTE), "Topic 7"
  end

  def test_an_exception_while_building_an_engine_is_raised
    assert_raises(KeyError) { cook("x", translate: ->(key) { raise KeyError, key }) }
    assert_equal "<p>x</p>", cook("x")
  end

  def test_a_lookup_with_the_wrong_type_raises
    assert_raises(TypeError) { cook(QUOTE, avatar_template: ->(_) { 1 }) }
  end

  def test_a_panic_becomes_an_exception
    error =
      assert_raises(Native::PanicError) do
        Native.cook_and_panic("x", OPTIONS.to_json, "{}", EXTENSIONS, lookups)
      end
    assert_match(/panic in the .* lookup \(at .*host\.rs:\d+/, error.message)
    assert_equal "<p>x</p>", cook("x")
  end

  def test_deep_nesting_raises_without_overflowing_the_stack
    polls = ->(n) { "[poll]\n" * n + "* a\n" + "[/poll]\n" * n }
    in_fiber = ->(raw) { Fiber.new { cook(raw) }.resume }
    assert_includes in_fiber.(polls.(200)), "data-poll-name"
    error = assert_raises(Native::PanicError) { in_fiber.(polls.(3000)) }
    assert_match(/nested too deeply/, error.message)
    assert_equal "<p>x</p>", cook("x")
  end

  def test_bad_options_raise
    assert_raises(Native::InvalidOptionsError) { cook("x", options: []) }
    rules = OPTIONS.merge("markdownItRules" => ["nope"])
    assert_raises(Native::InvalidOptionsError) { cook("x", options: rules) }
    override = OPTIONS.merge("featuresOverride" => ["discourse-math"])
    assert_raises(Native::UnsupportedError) { cook("x", options: override) }
  end

  def test_an_engine_is_reused_until_options_or_translations_change
    built, reused, = Native.engine_stats
    3.times { |i| cook("x", post: { topicId: i }) }
    assert_equal [built + 1, reused + 2, 1], Native.engine_stats

    refute_includes cook("[date=2026-12-17]", options: OPTIONS.merge("siteSettings" => {})), "x</p>"
    assert_equal [built + 2, reused + 2, 2], Native.engine_stats

    french = cook("[poll]\n* a\n[/poll]", translate: ->(key) { "fr:#{key}" })
    assert_includes french, "fr:poll.voters"
    assert_equal built + 3, Native.engine_stats[0]
  end

  def test_the_topic_belongs_to_the_cook
    same = cook(QUOTE, post: { topicId: 7 })
    other = cook(QUOTE, post: { topicId: 8 })
    refute_equal same, other
    assert_equal same, cook(QUOTE, post: { topicId: 7 })
  end

  def test_kept_engines_are_bounded
    20.times { |i| cook("x", options: OPTIONS.merge("n" => i)) }
    assert_equal 8, Native.engine_stats[2]
  end

  def test_a_lookup_can_cook
    html = cook(QUOTE, get_topic_info: ->(_) { { "title" => cook("inner"), "href" => "/t/1" } })
    assert_includes html, "inner"
  end

  def test_fibers_can_interleave_cooks
    fibers =
      %w[a b].map do |name|
        Fiber.new do
          cook(
            QUOTE,
            get_topic_info: ->(_) do
              Fiber.yield
              { "title" => name, "href" => "/" }
            end,
          )
        end
      end
    fibers.each(&:resume)
    results = fibers.map(&:resume)
    assert_includes results[0], ">a</a>"
    assert_includes results[1], ">b</a>"
  end

  def test_threads_and_forks
    expected = cook(QUOTE)
    results =
      8.times.map do
        Thread.new do
          50
            .times
            .map do
              cook(
                QUOTE,
                format_username: ->(u) do
                  Thread.pass
                  u
                end,
              )
            end
            .uniq
        end
      end
    assert_equal [[expected]], results.map(&:value).uniq

    3.times do
      reader, writer = IO.pipe
      pid =
        fork do
          writer.write(20.times.map { cook(QUOTE) }.uniq == [expected])
          exit!(0)
        end
      writer.close
      assert_equal "true", reader.read
      Process.wait(pid)
      assert_predicate $?, :success?
    end
  end

  def test_gc_stress
    raw = "#{QUOTE}\n\n#support ![a|10x10](upload://abc.png)"
    expected = cook(raw)
    GC.stress = true
    assert_equal expected, cook(raw)
    error =
      assert_raises(ArgumentError) do
        cook(raw, hashtag_lookup: ->(*) { raise ArgumentError, "x" * 50 })
      end
    GC.stress = false
    assert_equal "x" * 50, error.message
  ensure
    GC.stress = false
  end
end
