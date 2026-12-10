// Bytes over the JSON of Tauri's IPC. Electron's IPC copies a `Uint8Array` as it is (structured clone); Tauri's
// `invoke` sends JSON, where `JSON.stringify` makes a `Uint8Array` an object with index keys. So the shim sends bytes as
// `{"$bytes": "<base64>"}` and turns the same form in an answer or an event back into a `Uint8Array`, the type that the
// preload's decoders check (`instanceof Uint8Array`). The core reads and writes this form (for example
// `codebot_voice::bytes`, `codebot_app_catalog::bytes`, `codebot_account::inputs`).

/** The key of the JSON form of bytes. */
export const BYTES_KEY = "$bytes";

/** Bytes per `String.fromCharCode` call: well below the argument limits of the web views. */
const CHUNK = 0x2000;

type Base64Bytes = Uint8Array & { toBase64?: () => string };
type Base64Decoder = typeof Uint8Array & { fromBase64?: (text: string) => Uint8Array };

function toBase64(bytes: Uint8Array): string {
  const fast = (bytes as Base64Bytes).toBase64;
  if (typeof fast === "function") return fast.call(bytes);
  let binary = "";
  for (let start = 0; start < bytes.length; start += CHUNK) {
    binary += String.fromCharCode(...bytes.subarray(start, start + CHUNK));
  }
  return btoa(binary);
}

function fromBase64(text: string): Uint8Array | null {
  try {
    const fast = (Uint8Array as Base64Decoder).fromBase64;
    if (typeof fast === "function") return fast(text);
    const binary = atob(text);
    const bytes = new Uint8Array(binary.length);
    for (let index = 0; index < binary.length; index += 1) bytes[index] = binary.charCodeAt(index);
    return bytes;
  } catch {
    return null;
  }
}

function isPlainRecord(value: unknown): value is Record<string, unknown> {
  if (typeof value !== "object" || value === null) return false;
  const prototype = Object.getPrototypeOf(value);
  return prototype === Object.prototype || prototype === null;
}

/** A copy of `value` in which `change` replaced some items or fields; `value` itself when nothing changed. */
function mapped(value: unknown, change: (item: unknown) => unknown): unknown {
  if (Array.isArray(value)) {
    let copy: unknown[] | null = null;
    for (let index = 0; index < value.length; index += 1) {
      const item: unknown = value[index];
      const next = change(item);
      if (next === item) continue;
      copy ??= value.slice();
      copy[index] = next;
    }
    return copy ?? value;
  }
  if (isPlainRecord(value)) {
    let copy: Record<string, unknown> | null = null;
    for (const [key, item] of Object.entries(value)) {
      const next = change(item);
      if (next === item) continue;
      copy ??= { ...value };
      copy[key] = next;
    }
    return copy ?? value;
  }
  return value;
}

/** The arguments of a call with every `Uint8Array` (a Node `Buffer` too) and `ArrayBuffer` as `{"$bytes": base64}`. */
export function encodeBytes(value: unknown): unknown {
  if (value instanceof Uint8Array) return { [BYTES_KEY]: toBase64(value) };
  if (value instanceof ArrayBuffer) return { [BYTES_KEY]: toBase64(new Uint8Array(value)) };
  return mapped(value, encodeBytes);
}

/** An answer or an event with every `{"$bytes": base64}` (that key alone, valid base64) as a `Uint8Array`. */
export function decodeBytes(value: unknown): unknown {
  if (isPlainRecord(value)) {
    const keys = Object.keys(value);
    const encoded = value[BYTES_KEY];
    if (keys.length === 1 && keys[0] === BYTES_KEY && typeof encoded === "string") {
      return fromBase64(encoded) ?? value;
    }
  }
  return mapped(value, decodeBytes);
}
