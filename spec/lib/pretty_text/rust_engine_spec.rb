# frozen_string_literal: true

RSpec.describe PrettyText::RustEngine do
  fab!(:user) { Fabricate(:user, username: "alice") }
  fab!(:group) { Fabricate(:group, name: "team") }
  fab!(:category) { Fabricate(:category, slug: "support") }
  fab!(:tag) { Fabricate(:tag, name: "bug") }
  fab!(:upload)
  fab!(:topic) { Fabricate(:topic, title: "A quoted topic :smile:") }

  let(:quote) { "[quote=\"alice, post:1, topic:#{topic.id}\"]\nhi\n[/quote]" }

  before do
    user.update!(primary_group: group)
    group.add(user)
  end

  def cook_with(engine, raw, opts = {})
    PrettyText.stubs(:engine).returns(engine)
    PrettyText.cook(raw, opts.dup)
  end

  def expect_same_html(raw, opts = {})
    html = cook_with(engine, raw, opts)
    expect(html).to eq(cook_with(nil, raw, opts))
    html
  end

  shared_examples "a Rust engine" do
    it "cooks like MiniRacer, with what it looks up" do
      raw = <<~MD
        Hello @alice, see #support and #bug :heart: :) 😀

        ![image](#{upload.short_url})

        #{quote}

        ## A heading

        ```ruby
        puts 1
        ```

        https://example.com
      MD

      html = expect_same_html(raw, topic_id: topic.id + 1, user_id: user.id)
      expect(html).to include("hashtag-cooked", "group-team", "data-base62-sha1", "class=\"emoji\"")
    end

    it "applies watched words like MiniRacer" do
      Fabricate(:watched_word, action: WatchedWord.actions[:censor], word: "bad*")
      Fabricate(:watched_word, action: WatchedWord.actions[:censor], word: "*end")
      Fabricate(
        :watched_word,
        action: WatchedWord.actions[:replace],
        word: "colour",
        replacement: "color",
      )
      Fabricate(
        :watched_word,
        action: WatchedWord.actions[:link],
        word: "docs",
        replacement: "https://example.com/docs",
      )

      html = expect_same_html("badly coloured colour docs `badword` the weekend, 中文end")
      expect(html).to include("■", "color ")
    end

    it "replaces watched words that other replacements add like MiniRacer" do
      { "one" => "two two", "two" => "three" }.each do |word, replacement|
        Fabricate(
          :watched_word,
          action: WatchedWord.actions[:replace],
          word: word,
          replacement: replacement,
        )
      end

      expect_same_html("one two one :heart:")
    end

    it "takes the same cook options as MiniRacer" do
      raw = <<~MD
        :grin: @alice **bold** #support

        | a | b |
        |---|---|
        | 1 | 2 |

        [quote]
        hi
        [/quote]
      MD

      [
        ReviewableScoreSerializer::REASON_COOK_OPTIONS,
        { features_override: [] },
        { features_override: %w[emoji mentions text-post-process] },
        { markdown_it_rules: %w[emphasis] },
        { features: { table: false, code: false, quotes: false } },
      ].each { |opts| expect_same_html(raw, opts) }
    end

    it "uses the server's emoji" do
      engine_class = engine.class
      Emoji.stubs(:unicode_replacements_json).returns({ "😀" => "heart" }.to_json)
      changed = engine_class.new.tap(&:boot)
      expect(cook_with(changed, "😀")).to include("/heart.png")
    ensure
      Emoji.unstub(:unicode_replacements_json)
      engine_class.new.boot
    end

    it "raises for options that it can't use" do
      expect { cook_with(engine, "**hi**", markdown_it_rules: %w[nope]) }.to raise_error(
        ArgumentError,
        /unknown rule\(s\): nope/,
      )
    end

    it "cooks every fixture like MiniRacer" do
      skip "another plugin changes the Markdown" if described_class.unsupported_plugins.any?

      directory = Rails.root.join("vendor/pretty_text")
      settings = JSON.parse(File.read("#{directory}/rust/fixtures/settings.json"))
      defaults = JSON.parse(File.read("#{directory}/rust/fixtures/options.json"))
      defaults["siteSettings"] = settings

      fixtures = Dir["#{directory}/test/fixtures/*.json"].flat_map { JSON.parse(File.read(it)) }
      fixtures.map! { it.is_a?(String) ? { "input" => it } : it }
      cook = ->(&block) do
        block.call
      rescue MiniRacer::RuntimeError, ArgumentError
        "invalid options"
      end

      different =
        fixtures.reject do |fixture|
          options = defaults.merge(fixture["options"] || {})
          options["siteSettings"] = settings.merge(options["siteSettings"])
          arguments = [fixture["input"], options]
          js = -> { PrettyText.v8.call("__PrettyText.cook", *arguments) }
          cook.call { PrettyText.protect(&js) } ==
            cook.call { engine.cook(fixture["input"], options.deep_symbolize_keys) }
        end
      expect(different).to eq([])
    end

    it "cooks in a forked process" do
      expected = cook_with(engine, quote)
      reader, writer = IO.pipe
      pid =
        fork do
          writer.write(engine.cook("**hi**", PrettyText.markdown_options))
          exit!(0)
        end
      writer.close
      expect(reader.read).to eq("<p><strong>hi</strong></p>")
      Process.wait(pid)
      expect(cook_with(engine, quote)).to eq(expected)
    end

    it "raises what a lookup raises, then cooks again" do
      opts = { topic_id: topic.id + 1 }
      PrettyText::Helpers.stubs(:get_topic_info).raises(ActiveRecord::StatementInvalid, "gone")
      expect { cook_with(engine, quote, opts) }.to raise_error(
        ActiveRecord::StatementInvalid,
        "gone",
      )
      PrettyText::Helpers.unstub(:get_topic_info)
      expect(cook_with(engine, quote, opts)).to include("A quoted topic")
    end

    context "with the ported plugins" do
      before { skip("needs the plugins") if engine.send(:extensions).size < 5 }

      it "cooks their Markdown like MiniRacer" do
        SiteSetting.discourse_math_enabled = true
        html = expect_same_html(<<~MD)
          [spoiler]hidden[/spoiler]

          [details="More"]
          inside
          [/details]

          [poll]
          * one
          * two
          [/poll]

          [date=2026-12-17 time=10:00:00 timezone="Europe/Paris"]

          $$
          x^2
          $$
        MD
        expect(html).to include("spoiler", "<details>", "data-poll", "local-date", "math")
      end

      it "follows a change of locale, translation and settings" do
        poll = "[poll]\n* one\n[/poll]"
        expect(cook_with(engine, poll)).to include(">voters<")
        expect(I18n.with_locale(:fr) { cook_with(engine, poll) }).to include(">votant<")
        TranslationOverride.upsert!("en", "js.poll.voters.other", "electors")
        expect(cook_with(engine, poll)).to include(">electors<")
        SiteSetting.poll_enabled = false
        expect(cook_with(engine, poll)).not_to include("electors")
      end

      it "raises for blocks that nest too deep, then cooks again" do
        raw = "[poll]\n" * 1000 + "* a\n" + "[/poll]\n" * 1000
        expect { cook_with(engine, raw) }.to raise_error(described_class::Error)
        expect(cook_with(engine, "**hi**")).to eq("<p><strong>hi</strong></p>")
      end
    end
  end

  def self.boot(engine_class)
    engine = nil
    let(:engine) do
      engine ||=
        begin
          engine_class.stubs(:check_plugins!)
          engine_class.new.tap(&:boot)
        end
    end
  end

  describe PrettyText::WasmEngine do
    boot(described_class)
    include_examples "a Rust engine"

    it "stops a cook that takes too long" do
      stub_const(described_class, "FUEL", 100_000) do
        expect { cook_with(engine, "**hi** " * 10_000) }.to raise_error(
          PrettyText::RustEngine::Error,
        )
      end
    end
  end

  describe PrettyText::NativeEngine do
    boot(described_class)
    include_examples "a Rust engine"
  end

  describe ".from_env" do
    def from_env(name)
      stub_const(Object, "ENV", { "DISCOURSE_PRETTY_TEXT_ENGINE" => name }) do
        described_class.from_env
      end
    end

    it "picks the engine" do
      expect(from_env(nil)).to eq(nil)
      expect(from_env("mini_racer")).to eq(nil)
      expect(from_env("wasm")).to be_a(PrettyText::WasmEngine)
      expect(from_env("native")).to be_a(PrettyText::NativeEngine)
      expect { from_env("natvie") }.to raise_error(ArgumentError, /not "natvie"/)
    end
  end

  describe ".check_plugins!" do
    it "names a plugin that adds Markdown in JavaScript" do
      Dir.mktmpdir do |directory|
        FileUtils.mkdir_p("#{directory}/assets/javascripts/lib/discourse-markdown")
        File.write("#{directory}/assets/javascripts/lib/discourse-markdown/shout.js", "")
        plugin = stub(name: "shout", directory:, assets: [])
        Discourse.stubs(:plugins).returns([plugin])
        expect { described_class.check_plugins! }.to raise_error(
          described_class::UnsupportedPluginError,
          /- plugin shout/,
        )
      end
    end

    it "names a `:markdown_context` listener" do
      Discourse.stubs(:plugins).returns([])
      DiscourseEvent.stubs(:events).returns(markdown_context: [proc {}])
      expect { described_class.check_plugins! }.to raise_error(
        described_class::UnsupportedPluginError,
        /listener at #{__FILE__}/,
      )
    end
  end
end
