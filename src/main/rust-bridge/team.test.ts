// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: the test feeds JSON-shaped values to typed codec functions; the compared outcome is the check.
import { existsSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";
import {
  decodeTeamProtocolSupportExpanded,
  teamCapabilityHeaders,
} from "../../../packages/contracts/src/team-protocol/current";
import {
  decodeTeamProtocolV2EventFrame,
  encodeTeamProtocolV2Frame,
} from "../../../packages/contracts/src/team-protocol/webrtc-framing";
import { RustBridgeClient } from "./client";
import { rustTeamEnabled, teamApi } from "./team";

const target = process.env.CARGO_TARGET_DIR ?? "";
const binary = join(target, "debug", process.platform === "win32" ? "codebot-core.exe" : "codebot-core");
const built = target !== "" && existsSync(binary);

describe("rust team adapter", () => {
  it("is off unless the flag is set", () => {
    expect(rustTeamEnabled({})).toBe(false);
    expect(rustTeamEnabled({ CODEBOT_RUST_TEAM: "on" })).toBe(true);
  });

  it("sends team: names through the shared connection", async () => {
    const calls: Array<[string, unknown]> = [];
    const api = teamApi({
      request: ((method: string, params?: unknown) => {
        calls.push([method, params]);
        return Promise.resolve("tok");
      }) as RustBridgeClient["request"],
    });
    expect(await api.hashToken("a")).toBe("tok");
    expect(calls).toEqual([["team:auth.hashToken", { token: "a" }]]);
  });

  it.skipIf(!built || process.platform === "win32")("answers like the TypeScript codec", async () => {
    const client = new RustBridgeClient({ command: binary });
    await client.start();
    const api = teamApi(client);
    try {
      const support = {
        appVersion: "1",
        protocol: { minimum: 3, maximum: 10 },
        capabilities: ["browser-control"],
        absent: ["agent-runtime-snapshots"],
      };
      expect(await api.decodeSupport(support)).toEqual(decodeTeamProtocolSupportExpanded(support));
      await expect(api.decodeSupport({})).rejects.toThrow("Invalid Team API compatibility response.");
      const frame = { version: 2, type: "event", sequence: 4, payload: { b: 1, a: [1.5, 1e21] } };
      expect(await api.encodeFrame(frame)).toBe(encodeTeamProtocolV2Frame(frame as never));
      const text = '{"version":2,"type":"event-ack","throughSequence":3}';
      expect(await api.decodeFrame("event", text)).toEqual(decodeTeamProtocolV2EventFrame(text));
      expect(await api.capabilityHeaders(10, ["browser-control"])).toEqual(
        teamCapabilityHeaders(10, ["browser-control"]),
      );
      const chunk = await api.encodeFileChunk({ transferId: "t1", offset: 7, bytes: new Uint8Array([1, 2, 3]) });
      expect(await api.decodeFileChunk(chunk)).toEqual({
        transferId: "t1",
        offset: 7,
        bytes: new Uint8Array([1, 2, 3]),
      });
    } finally {
      await client.stop();
    }
  });
});
