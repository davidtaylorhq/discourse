# discourse_pretty_text

Discourse's Markdown engine, ported from JavaScript to Rust. `PrettyText.markdown` can use it in place of the JavaScript that runs in MiniRacer, and gets the same HTML.

There are two builds of the same Rust code:

- **wasm**: a WebAssembly component that runs in Wasmtime. Each cook gets a new instance with a limit on its memory and on the instructions it runs. It works on every platform that the `wasmtime` gem supports.
- **native**: a Ruby extension. It runs in the Ruby process, holds the GVL while it cooks, and has no limit on time or memory. A panic, or blocks nested more than 250 deep, raise a Ruby error.

## In the browser

With either build on the server, the composer preview uses the same Rust code in the browser, as a WebAssembly module of 2.9 MB (0.8 MB with gzip, 0.6 MB with brotli). It loads when the composer opens. There is no fallback: if it fails, the error is in the console and the preview stays as it was.

Everything else in the browser uses the JavaScript engine: the rich text editor, chat, link detection and single calls to `cook`. The composer detects links as you paste, so it still loads markdown-it too.

With `mini_racer`, the browser loads none of this.

## Choose an engine

Set `DISCOURSE_PRETTY_TEXT_ENGINE` before Discourse starts:

| Value | Engine |
|---|---|
| `mini_racer`, or not set | The JavaScript engine in MiniRacer. This gem isn't loaded. |
| `wasm` | The WebAssembly component |
| `native` | The Ruby extension |

Discourse reads the variable once, at boot, and refuses any other value. Rebake a post to see a change of engine, since posts keep their cooked HTML.

The other `PrettyText` helpers that run JavaScript, such as `PrettyText.sanitize` and `PrettyText.unescape_emoji`, use MiniRacer with every engine.

## Plugins

The Rust code has the Markdown of these plugins: discourse-details, discourse-local-dates, discourse-math, poll and spoiler-alert.

Discourse doesn't start with `wasm` or `native` while another plugin adds Markdown in JavaScript. The error names the plugin. These official plugins do:

- bundled with core: chat, checklist, discourse-ai, discourse-events, discourse-graphviz, discourse-policy and footnote
- separate: discourse-bbcode and discourse-bbcode-color

A standard install has some of them. In development, choose the plugins to load:

```
LOAD_PLUGINS=discourse-details,discourse-local-dates,discourse-math,poll,spoiler-alert \
  DISCOURSE_PRETTY_TEXT_ENGINE=native bin/rails server
```

## Platforms

`native` is built for Ruby 4.0 on `x86_64-linux`, `aarch64-linux` and `arm64-darwin`. On Linux it needs glibc 2.30 or later, so it doesn't run on musl. The `arm64-darwin` build hasn't been run yet, so try it on a Mac before you rely on it. On any other platform it raises an error that suggests `wasm`.

## Build

You need Docker. You don't need Rust, and `bundle install` never compiles anything here.

```
vendor/pretty_text/bin/build all            # every binary
vendor/pretty_text/bin/build wasm           # only the component
vendor/pretty_text/bin/build browser        # only the module for the composer preview
vendor/pretty_text/bin/build native         # only the extensions
vendor/pretty_text/bin/build aarch64-linux  # one platform's extension
vendor/pretty_text/bin/build --check        # do the binaries match the source?
vendor/pretty_text/bin/build licenses       # update THIRD_PARTY_LICENSES.md
```

After a change in `rust`, `docker` or `bin/build`, run `all` and commit the binaries with the source. `lib/discourse_pretty_text/binaries.txt` records the hash of the source that each binary came from, and `--check` compares them.

To add a platform, add its [rb-sys image](https://hub.docker.com/u/rbsys) to `bin/build`.

## Test

```
vendor/pretty_text/bin/build test                     # the Rust tests, in Docker
bundle exec ruby vendor/pretty_text/test/native_test.rb
bin/rspec spec/lib/pretty_text/rust_engine_spec.rb    # both builds against MiniRacer
```

The last one cooks the inputs in `test/fixtures` with every engine and expects the same HTML. To run any other spec with a Rust engine, set `DISCOURSE_PRETTY_TEXT_ENGINE`.

## Change the Markdown

A change to `frontend/discourse-markdown-it`, to `frontend/discourse/pretty-text` or to a ported plugin's `discourse-markdown` file needs the same change here:

1. Add an input to `test/fixtures` that shows the change.
2. Change the Rust code and build it.
3. Run the spec.

After an update to emoji, markdown-it or moment-timezone, write the data tables again, then build:

```
node vendor/pretty_text/bin/generate-data.mjs
bin/rails runner 'print Emoji.unicode_replacements_json' > vendor/pretty_text/rust/wasm/warmup/emoji.json
```

## Layout

- `rust/engine`: ports of markdown-it, linkify-it and xss, and Discourse's own rules
- `rust/extensions`: the plugins' Markdown, one module for each
- `rust/wasm`: the component. `wit/pretty_text.wit` is its interface.
- `rust/snapshot`: runs the component's warm-up at build time and saves its memory, so that a new instance starts warm. That memory is most of the size of `engine.wasm`.
- `rust/native`: the Ruby extension
- `rust/browser`: the module for the composer preview. `frontend/discourse/app/static/markdown-it/rust-engine.js` loads it and answers its lookups.
- `lib/pretty_text/rust_engine.rb`, `wasm_engine.rb` and `native_engine.rb` in Discourse: the Ruby side

## Known gaps

- A plugin can't add server-side Markdown of its own, as [Plugins](#plugins) says.
- `features_override` can't name `discourse-math`, which chat does when both plugins are on, and `features` can't turn a ported plugin's feature off. Both raise an error.
- A watched word in regular expression mode raises an error if it uses JavaScript syntax that the port can't translate, such as a lookbehind of variable length.
- In translations with a plural, a lookup gets the text for zero.
- On macOS, `wasm` loads the engine after the fork, in each process.
