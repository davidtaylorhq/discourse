# frozen_string_literal: true

require "wasmtime"

module PrettyText
  # Cooks each text in a new instance of the Rust engine's WebAssembly component, with limits on its time and memory.
  # The component is a snapshot of an engine that has already cooked, so a new instance starts warm.
  class WasmEngine < RustEngine
    INTERFACE = "discourse:pretty-text/engine@0.3.0"
    HOST_INTERFACE = "discourse:pretty-text/host@0.3.0"
    MAX_MEMORY_BYTES = 512 * 1024 * 1024
    # Counts Wasm instructions, not the time that lookups take.
    FUEL = 200_000_000_000
    # Wasm runs on the calling thread's stack, which Wasmtime doesn't check.
    CONFIG = { consume_fuel: true, max_wasm_stack: 256 * 1024 }.freeze
    # On macOS, Wasm can't run in a process whose parent has made a `Wasmtime::Engine`: https://github.com/bytecodealliance/wasmtime-rb/pull/700
    LOAD_AFTER_FORK = RUBY_PLATFORM.include?("darwin")

    def initialize
      @load_mutex = Mutex.new
    end

    def boot
      super
      @emoji = Emoji.unicode_replacements_json
      @emoji = nil if File.read(DiscoursePrettyText::EMOJI_PATH) == @emoji
      in_child_process { compile }
      load_component if !LOAD_AFTER_FORK
    end

    def warm_up
      super if !LOAD_AFTER_FORK
    end

    def cook(text, options)
      load_component if !@linker
      store = Wasmtime::Store.new(@engine, limits: { memory_size: MAX_MEMORY_BYTES })
      store.set_fuel(FUEL)
      instance = @linker.instantiate(store, @component)
      call(instance, "set-emoji-unicode-replacements", @emoji) if @emoji
      call(instance, "use-extensions", extensions)
      call(instance, "cook", text.to_s, options.to_json)
    rescue Wasmtime::Error => e
      raise Error, e.message
    ensure
      # Ruby's GC doesn't see how much memory an instance has.
      store&.close
    end

    private

    def call(instance, name, *args)
      result = instance.get_func([INTERFACE, name]).call(*args)
      return result.ok if result.ok?

      error = result.error
      raise Error, "#{name}: #{error}" if error.is_a?(String)
      raise ArgumentError, "invalid cook options: #{error.value}" if error.name == "invalid-options"
      raise UnsupportedOptionsError, error.value
    end

    def load_component
      @load_mutex.synchronize do
        return if @linker
        @engine = Wasmtime::Engine.new(**CONFIG, parallel_compilation: false)
        @component =
          Wasmtime::Component::Component.deserialize(@engine, File.binread(cache_path(@engine)))
        linker = Wasmtime::Component::Linker.new(@engine)
        linker.instance(HOST_INTERFACE) do |host|
          lookups.each { |name, lookup| host.func_new(name, &lookup) }
        end
        @linker = linker
      end
    end

    # Compiled code is loaded without checks, so only this user may write to the directory.
    def cache_directory
      directory = Rails.root.join("tmp/pretty_text_wasm_#{Process.euid}").to_s
      FileUtils.mkdir_p(directory, mode: 0o700)
      stat = File.stat(directory)
      if !stat.owned? || stat.mode.anybits?(0o022)
        raise Error, "#{directory} must belong to the current user, and nobody else may write to it"
      end
      directory
    end

    def cache_path(engine)
      key = [
        Wasmtime::VERSION,
        RUBY_PLATFORM,
        CONFIG.inspect,
        engine.precompile_compatibility_key,
        Digest::SHA256.file(DiscoursePrettyText::WASM_PATH).hexdigest,
      ]
      "#{cache_directory}/#{Digest::SHA256.hexdigest(key.join("\0"))}.cwasm"
    end

    def compile
      engine = Wasmtime::Engine.new(**CONFIG)
      path = cache_path(engine)
      return if File.exist?(path)

      component = Wasmtime::Component::Component.from_file(engine, DiscoursePrettyText::WASM_PATH)
      temporary = "#{path}.#{Process.pid}"
      File.binwrite(temporary, component.serialize, perm: 0o600)
      File.rename(temporary, path)
      Dir.glob("#{cache_directory}/*.cwasm").each { File.delete(it) if it != path }
    end

    # Keeps the compiler's threads and memory out of the process that forks the workers.
    def in_child_process
      reader, writer = IO.pipe
      pid =
        fork do
          yield
          exit!(0)
        rescue Exception => e
          writer.write("#{e.class}: #{e.message}")
          writer.close
          exit!(1)
        end
      writer.close
      message = reader.read
      _, status = Process.wait2(pid)
      raise Error, "can't compile the Markdown engine: #{message}" if !status.success?
    ensure
      reader&.close
    end
  end
end
