// The frames between the hidden Team WebRTC page and the shell (crates/team-webrtc/src/page.rs `encode_frame`,
// `decode_frame`): `CBW1`, the header length (u32, little-endian), the header (the message as JSON, without an
// ArrayBuffer `data`), then the bytes of `data` when the header has `"$binary": true`. Frames to the shell also carry
// `"$seq"` (0, 1, 2, ...), as separate `invoke` calls can arrive out of order.
import { type DynamicRecord, isDynamicRecord } from "../../../../packages/contracts/src/runtime-values";

const MAGIC = [0x43, 0x42, 0x57, 0x31];
const HEADER_START = 8;
const BINARY_KEY = "$binary";
const SEQUENCE_KEY = "$seq";

/** The frame of one message (`encode_frame` in page.rs). */
export function encodeFrame(message: unknown, sequence: number | null): Uint8Array {
  const fields: DynamicRecord = isDynamicRecord(message) ? message : {};
  const { data, ...rest } = fields;
  const binary = data instanceof ArrayBuffer ? new Uint8Array(data) : null;
  const body: DynamicRecord = binary ? { ...rest, [BINARY_KEY]: true } : fields;
  const header: DynamicRecord = sequence === null ? body : { ...body, [SEQUENCE_KEY]: sequence };
  const json = new TextEncoder().encode(JSON.stringify(header));
  const frame = new Uint8Array(HEADER_START + json.length + (binary?.length ?? 0));
  frame.set(MAGIC, 0);
  new DataView(frame.buffer).setUint32(4, json.length, true);
  frame.set(json, HEADER_START);
  if (binary) frame.set(binary, HEADER_START + json.length);
  return frame;
}

/** The message of one frame from the shell (`decode_frame` in page.rs), or `null` for other bytes. */
export function decodeFrame(data: ArrayBuffer): DynamicRecord | null {
  const bytes = new Uint8Array(data);
  if (bytes.length < HEADER_START || MAGIC.some((byte, index) => bytes[index] !== byte)) return null;
  const end = HEADER_START + new DataView(data).getUint32(4, true);
  if (end > bytes.length) return null;
  let header: unknown;
  try {
    header = JSON.parse(new TextDecoder().decode(bytes.subarray(HEADER_START, end)));
  } catch {
    return null;
  }
  if (!isDynamicRecord(header)) return null;
  const { [BINARY_KEY]: binary, [SEQUENCE_KEY]: _sequence, ...message } = header;
  if (binary === true) return { ...message, data: data.slice(end) };
  if (binary !== undefined || end !== bytes.length) return null;
  return message;
}
