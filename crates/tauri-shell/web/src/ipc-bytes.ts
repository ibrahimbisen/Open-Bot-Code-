// Bytes over the JSON of Tauri's IPC. Electron's IPC copies a `Uint8Array` as it is (structured clone); Tauri's
// `invoke` sends JSON, where `JSON.stringify` makes a `Uint8Array` an object with index keys. So the shim sends bytes as
// `{"$bytes": "<base64>"}` and turns the same form in an answer or an event back into a `Uint8Array`, the type that the
// preload's decoders check (`instanceof Uint8Array`). The core reads and writes this form (for example
// `codebot_voice::bytes`, `codebot_app_catalog::bytes`, `codebot_account::inputs`).

import { isDynamicRecord } from "../../../../packages/contracts/src/runtime-values";

/** The key of the JSON form of bytes. */
export const BYTES_KEY = "$bytes";

/** The arguments of a call as Tauri's `invoke` sends them: JSON values, bytes as `{"$bytes": base64}`. */
export type WireValue = null | boolean | number | string | readonly WireValue[] | WireRecord;
export interface WireRecord {
  readonly [key: string]: WireValue;
}

/** An answer or an event of the shell: JSON values, with each `{"$bytes": base64}` as a `Uint8Array`. */
export type IpcValue = null | boolean | number | string | Uint8Array | readonly IpcValue[] | IpcRecord;
export interface IpcRecord {
  readonly [key: string]: IpcValue;
}

/** Bytes per `String.fromCharCode` call: well below the argument limits of the web views. */
const CHUNK = 0x2000;

interface NativeEncoder {
  toBase64(): string;
}
interface NativeDecoder {
  fromBase64(text: string): Uint8Array;
}
interface JsonConvertible {
  toJSON(key: string): unknown;
}

/** `Uint8Array.prototype.toBase64` (Safari 18.2 and later); older web views lack it. */
function hasNativeEncoder(bytes: Uint8Array): bytes is Uint8Array & NativeEncoder {
  return "toBase64" in bytes && typeof bytes.toBase64 === "function";
}

/** `Uint8Array.fromBase64` (Safari 18.2 and later). */
function hasNativeDecoder(decoder: typeof Uint8Array): decoder is typeof Uint8Array & NativeDecoder {
  return "fromBase64" in decoder && typeof decoder.fromBase64 === "function";
}

function isJsonConvertible(value: unknown): value is JsonConvertible {
  return typeof value === "object" && value !== null && "toJSON" in value && typeof value.toJSON === "function";
}

function toBase64(bytes: Uint8Array): string {
  if (hasNativeEncoder(bytes)) return bytes.toBase64();
  let binary = "";
  for (let start = 0; start < bytes.length; start += CHUNK) {
    binary += String.fromCharCode(...bytes.subarray(start, start + CHUNK));
  }
  return btoa(binary);
}

function fromBase64(text: string): Uint8Array | null {
  try {
    if (hasNativeDecoder(Uint8Array)) return Uint8Array.fromBase64(text);
    const binary = atob(text);
    const bytes = new Uint8Array(binary.length);
    for (let index = 0; index < binary.length; index += 1) bytes[index] = binary.charCodeAt(index);
    return bytes;
  } catch {
    return null;
  }
}

/**
 * `value` as `JSON.stringify` writes it, with bytes as `{"$bytes": base64}`; `undefined` where `JSON.stringify` leaves
 * the value out (a function, a symbol, `undefined`): an object drops that key, an array writes `null`. `toJSON` (a
 * `Date`) and boxed primitives are followed, numbers that are not finite are `null`, a `BigInt` and a cycle throw a
 * `TypeError` as `JSON.stringify` does. `Object.fromEntries` keeps every key as a key, `__proto__` too.
 */
function toWire(value: unknown, key: string, parents: readonly object[]): WireValue | undefined {
  if (value instanceof Uint8Array) return { [BYTES_KEY]: toBase64(value) };
  if (value instanceof ArrayBuffer) return { [BYTES_KEY]: toBase64(new Uint8Array(value)) };
  let json = value;
  if (isJsonConvertible(json)) json = json.toJSON(key);
  if (json instanceof Number || json instanceof String || json instanceof Boolean) json = json.valueOf();
  if (json === null || typeof json === "boolean" || typeof json === "string") return json;
  if (typeof json === "number") return Number.isFinite(json) ? json : null;
  if (typeof json === "bigint") throw new TypeError("Do not know how to serialize a BigInt");
  if (typeof json !== "object") return undefined;
  if (parents.includes(json)) throw new TypeError("Converting circular structure to JSON");
  const path = [...parents, json];
  if (Array.isArray(json)) return json.map((item, index) => toWire(item, String(index), path) ?? null);
  const entries: [string, WireValue][] = [];
  for (const [field, item] of Object.entries(json)) {
    const wire = toWire(item, field, path);
    if (wire !== undefined) entries.push([field, wire]);
  }
  return Object.fromEntries(entries);
}

/**
 * The arguments of a call as JSON (`JSON.stringify`'s rules), with every `Uint8Array` (a Node `Buffer` too) and
 * `ArrayBuffer` as `{"$bytes": base64}`.
 */
export function encodeBytes(value: unknown): WireValue {
  return toWire(value, "", []) ?? null;
}

/**
 * An answer or an event with every `{"$bytes": base64}` (that key alone, valid base64) as a `Uint8Array`. Bytes that
 * are bytes already (a live view frame's `image`, browser-live-view.ts) stay as they are; another value that JSON cannot
 * carry is `null`.
 */
export function decodeBytes(value: unknown): IpcValue {
  if (value === null || typeof value === "boolean" || typeof value === "string" || typeof value === "number") {
    return value;
  }
  if (value instanceof Uint8Array) return value;
  if (Array.isArray(value)) return value.map(decodeBytes);
  if (!isDynamicRecord(value)) return null;
  const encoded = value[BYTES_KEY];
  if (typeof encoded === "string" && Object.keys(value).length === 1) {
    const bytes = fromBase64(encoded);
    if (bytes) return bytes;
  }
  return Object.fromEntries(Object.entries(value).map(([field, item]) => [field, decodeBytes(item)]));
}
