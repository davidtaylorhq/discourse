import { customEmojiUrls } from "pretty-text/emoji";
import { cachedInlineOnebox } from "pretty-text/inline-oneboxer";
import { lookupCache } from "pretty-text/oneboxer-cache";
import { markdownPaths } from "discourse/lib/get-url";
import { i18n } from "discourse-i18n";
import buildOptions from "./options.js";

const encoder = new TextEncoder();
const decoder = new TextDecoder();

let wasm;
let loading;
let configuredWith;
let currentOptions;

const lookups = {
  // Plural texts need a count, and the engine only uses their form for zero.
  translate: (key) => i18n(key, { count: 0 }),
  formatUsername: (username) => currentOptions.formatUsername(username),
  quotedPost: (postNumber, topicId) => ({
    avatar: currentOptions.lookupAvatarByPostNumber?.(
      postNumber ?? undefined,
      topicId ?? undefined
    ),
    group: currentOptions.lookupPrimaryUserGroupByPostNumber?.(
      postNumber ?? undefined,
      topicId ?? undefined
    ),
  }),
  onebox: (url) => lookupCache(url),
  inlineOnebox: (url) => cachedInlineOnebox(url),
};

function read(pointer, length) {
  return decoder.decode(new Uint8Array(wasm.memory.buffer, pointer, length));
}

function write(text) {
  const bytes = encoder.encode(text);
  const pointer = wasm.alloc(bytes.length);
  new Uint8Array(wasm.memory.buffer, pointer, bytes.length).set(bytes);
  return [pointer, bytes.length];
}

const host = {
  lookup(pointer, length) {
    const [name, ...args] = JSON.parse(read(pointer, length));
    const bytes = encoder.encode(
      JSON.stringify(lookups[name](...args) ?? null)
    );
    const answer = wasm.alloc(4 + bytes.length);
    new DataView(wasm.memory.buffer).setUint32(answer, bytes.length, true);
    new Uint8Array(wasm.memory.buffer, answer + 4, bytes.length).set(bytes);
    return answer;
  },
  fail(pointer, length) {
    throw new Error(`Rust Markdown engine: ${read(pointer, length)}`);
  },
};

async function load() {
  const url = new URL("./pretty-text.wasm", import.meta.url);
  const { instance } = await WebAssembly.instantiateStreaming(fetch(url), {
    host,
  });
  wasm = instance.exports;
}

function cook(text, options, json) {
  currentOptions = options;
  if (configuredWith !== json) {
    configuredWith = null;
    wasm.configure(...write(json));
    configuredWith = json;
  }

  const input = write(text);
  const html = wasm.cook(...input, Math.random());
  const length = new DataView(wasm.memory.buffer).getUint32(html, true);
  const result = read(html + 4, length);
  wasm.release(html, 4 + length);
  return result;
}

/**
 * Loads the Rust engine and returns a function that cooks with `options`.
 *
 * @param {Object} options - The engine options, as the JavaScript engine takes them.
 * @param {string[]} extensions - The plugins' Markdown extensions, in the order to set them up.
 */
export async function generateCookFunction(options, extensions) {
  await (loading ??= load());

  const built = buildOptions(options);
  const json = JSON.stringify({
    ...built,
    currentUser: undefined,
    extensions,
    paths: markdownPaths(),
    customEmoji: customEmojiUrls(),
    getTopicInfo: false,
  });
  return (text) => cook(text ?? "", built, json);
}
