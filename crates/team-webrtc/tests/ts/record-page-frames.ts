// Records the frames of the Tauri page shim (crates/tauri-shell/web/src/team-webrtc-frames.ts) for
// `tests/page_frames.rs`, which decodes them with `page::decode_frame` and encodes them again byte for byte:
//   $OBC/tools/heavy.sh bun crates/team-webrtc/tests/ts/record-page-frames.ts
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import type { DynamicRecord } from "../../../../packages/contracts/src/runtime-values";
import { encodeFrame } from "../../../tauri-shell/web/src/team-webrtc-frames";

const bytes = (values: number[]) => new Uint8Array(values).buffer;
const messages: { message: DynamicRecord; sequence: number | null }[] = [
  { message: { type: "bridge-ready" }, sequence: 0 },
  { message: { type: "command-complete", commandId: "c-1" }, sequence: 1 },
  { message: { type: "data", peerId: "p", channel: "rpc", data: '{"version":2,"type":"auth-init"}' }, sequence: 2 },
  { message: { type: "data", peerId: "p", channel: "files", data: bytes([0, 1, 2, 255]) }, sequence: 3 },
  { message: { type: "data", peerId: "p", channel: "desktop", data: bytes([]) }, sequence: 4 },
  { message: { type: "signal-closed", peerId: "p", code: "4000", terminal: true }, sequence: 5 },
  {
    message: { type: "ice-path", peerId: "p", side: "host", local: "relay", remote: "host", nested: { a: [1, "é"] } },
    sequence: 6,
  },
  { message: { type: "send", commandId: "x", peerId: "p", channel: "rpc", data: "text ünïcödé ☃" }, sequence: null },
  { message: { type: "send", commandId: "y", peerId: "p", channel: "files", data: bytes([9, 8, 7]) }, sequence: null },
];
const cases = messages.map(({ message, sequence }) => {
  const { data, ...fields } = message;
  return {
    sequence,
    fields: data instanceof ArrayBuffer ? fields : message,
    binary: data instanceof ArrayBuffer ? Buffer.from(data).toString("base64") : null,
    frame: Buffer.from(encodeFrame(message, sequence)).toString("base64"),
  };
});
const out = join(import.meta.dirname, "../fixtures/page-frames.json");
writeFileSync(out, `${JSON.stringify(cases, null, 2)}\n`);
console.log(`${cases.length} frames -> ${out}`);
