import { describe, expect, it } from "vitest";
import { decodeFrame, encodeFrame } from "./team-webrtc-frames";

const toBuffer = (bytes: Uint8Array): ArrayBuffer => bytes.slice().buffer;

/** A frame as page.rs `encode_frame` makes it (header bytes as given). */
function frame(header: string, binary: number[] = []): ArrayBuffer {
  const json = new TextEncoder().encode(header);
  const bytes = new Uint8Array(8 + json.length + binary.length);
  bytes.set([0x43, 0x42, 0x57, 0x31]);
  new DataView(bytes.buffer).setUint32(4, json.length, true);
  bytes.set(json, 8);
  bytes.set(binary, 8 + json.length);
  return bytes.buffer;
}

describe("the Team WebRTC page frames", () => {
  it("encodes text and binary data and the sequence number", () => {
    expect(decodeFrame(toBuffer(encodeFrame({ type: "data", data: "hi" }, 4)))).toEqual({ type: "data", data: "hi" });
    const binary = encodeFrame({ type: "data", data: new Uint8Array([1, 2, 3]).buffer }, 0);
    const header = new TextDecoder().decode(binary.subarray(8, 8 + new DataView(binary.buffer).getUint32(4, true)));
    expect(JSON.parse(header)).toEqual({ type: "data", $binary: true, $seq: 0 });
    expect([...binary.subarray(binary.length - 3)]).toEqual([1, 2, 3]);
  });

  it("decodes the shell's commands, binary data as an ArrayBuffer", () => {
    const decoded = decodeFrame(frame('{"type":"send","channel":"files","$binary":true}', [7, 8]));
    expect(decoded?.type).toBe("send");
    const data = decoded?.data;
    if (!(data instanceof ArrayBuffer)) throw new Error("The data is not an ArrayBuffer.");
    expect([...new Uint8Array(data)]).toEqual([7, 8]);
    expect(decodeFrame(frame('{"type":"connect","token":"t"}'))).toEqual({ type: "connect", token: "t" });
  });

  it("refuses bytes that are not a frame", () => {
    expect(decodeFrame(new ArrayBuffer(4))).toBeNull();
    expect(decodeFrame(frame("[1]"))).toBeNull();
    expect(decodeFrame(frame("{bad"))).toBeNull();
    expect(decodeFrame(frame('{"type":"x"}', [1]))).toBeNull();
    expect(decodeFrame(frame('{"type":"x","$binary":1}'))).toBeNull();
    const short = new Uint8Array(frame('{"type":"x"}'));
    expect(decodeFrame(short.slice(0, short.length - 1).buffer)).toBeNull();
  });
});
