// Records the WebRTC HTTP adapters v3..v10 and http-codecs.ts into crates/team/tests/fixtures/adapter-webrtc.json.
// Run: bun crates/team/tests/ts/record-webrtc.ts
import "./tz-patch";
import { join } from "node:path";
import { toWireAgentKeys, toWireAgentKeysObjectForPath } from "../../../../packages/contracts/src/team-protocol/current-agent-keys";
import { teamHttpCodec } from "../../../../packages/contracts/src/team-protocol/http-codecs";
import * as w3 from "../../../../packages/contracts/src/team-protocol/v3-webrtc-adapter";
import * as w4 from "../../../../packages/contracts/src/team-protocol/v4-webrtc-adapter";
import * as w5 from "../../../../packages/contracts/src/team-protocol/v5-webrtc-adapter";
import * as w6 from "../../../../packages/contracts/src/team-protocol/v6-webrtc-adapter";
import * as w7 from "../../../../packages/contracts/src/team-protocol/v7-webrtc-adapter";
import * as w8 from "../../../../packages/contracts/src/team-protocol/v8-webrtc-adapter";
import * as w9 from "../../../../packages/contracts/src/team-protocol/v9-webrtc-adapter";
import * as w10 from "../../../../packages/contracts/src/team-protocol/v10-webrtc-adapter";
import { record, save, type FnTable } from "./adapter-lib";
import { SAMPLES, type Sample } from "./adapter-samples";
import { FEATURE_SAMPLES } from "./adapter-samples-features";

const J = JSON.stringify;
const ALL = { historyExtent: true, uiBlocks: true, subagents: true, promptMultiSelect: true, videoGeneration: true, usageTertiary: true, usageGroups: true, usageReadFailed: true, agentPendingRuntime: true, memoryChanges: true, queueHold: true, queueHoldSignIn: true };
const OPERATION = "123e4567-e89b-42d3-a456-426614174000";
const caps = (n: number) => Array.from({ length: n }, (_, i) => `capability-${i}`);
const EXTRA: Sample[] = [];
const add = (method: string, path: string, kind: "req" | "res", status: number, value: unknown) =>
  EXTRA.push({ id: `extra ${kind} ${method} ${path} ${status} #${EXTRA.length}`, method, path, kind, status, value });
add("POST", "/v1/agents", "req", 200, { name: "Bot", provider: "codex", model: "gpt-5.1", operationId: OPERATION });
add("POST", "/v1/agents", "req", 200, { name: "Bot", provider: "codex", model: "gpt-5.1" });
add("GET", "/v1/compatibility", "res", 200, { appVersion: "1", protocol: { minimum: 1, maximum: 10 }, capabilities: caps(80), absent: ["agents"], providers: ["codex"] });
add("GET", "/v1/compatibility", "res", 200, { appVersion: "1", protocol: { minimum: 1, maximum: 9 }, capabilities: caps(200) });
add("GET", "/v1/compatibility?x=1", "res", 200, { appVersion: "1", protocol: { minimum: 1, maximum: 9 }, capabilities: caps(3) });
add("DELETE", "/v1/agents/agent-1", "res", 204, null);
add("DELETE", "/v1/agents/agent-1", "req", 200, null);
add("DELETE", "/v1/agents/agent-1", "req", 200, { a: 1 });
add("GET", "/v1/agents/agent-1/usage", "req", 200, null);
add("GET", "/v1/agents/agent-1/usage", "req", 200, { a: 1 });
add("POST", "/v1/agents/agent-1/routines/r1/test", "req", 200, {});
add("POST", "/v1/agents/agent-1/routines/r1/test", "req", 200, { a: 1 });
add("GET", "/v1/browser/display", "req", 200, { a: 1 });
add("POST", "/v1/agents/agent-1/duplicate", "req", 200, { operationId: OPERATION });
add("GET", "/v1/remote-screen/sessions/abc-1/viewer", "res", 200, null);
add("GET", "/v1/remote-screen/sessions/abc-1/viewer", "res", 500, [1, "x", { a: null }]);

const toWire = (sample: any, value: any) =>
  J(value && typeof value === "object" && !Array.isArray(value) ? toWireAgentKeysObjectForPath(sample.path, value) : toWireAgentKeys(value));
const adapters: Record<number, any> = { 3: w3, 4: w4, 5: w5, 6: w6, 7: w7, 8: w8, 9: w9, 10: w10 };
const table: FnTable = {
  // the wire form: what the version 8 current HTTP adapter writes (falls back to the agent keys)
  toWire: (sample, value) => {
    try {
      const t = sample.kind === "req" ? J(w8.encodeTeamProtocolV8WebRtcHttpRequest(sample.method, sample.path, value)) : J(w8.encodeTeamProtocolV8WebRtcHttpResponse(sample.method, sample.path, sample.status, value));
      if (typeof t === "string") return t;
    } catch {}
    return toWire(sample, value);
  },
  c: { req: {}, res: {} },
  w: { req: {}, res: {} },
};
for (const n of [3, 4, 5, 6, 7, 8]) {
  const a = adapters[n];
  const P = `TeamProtocolV${n}WebRtcHttp`;
  table.c.req[`w${n}.encReq`] = (s, v) => J(a[`encode${P}Request`](s.method, s.path, v));
  table.c.res[`w${n}.encRes`] = (s, v) => J(a[`encode${P}Response`](s.method, s.path, s.status, v));
  table.w.req[`w${n}.decReq`] = (s, v) => J(a[`decode${P}Request`](s.method, s.path, v));
  table.w.res[`w${n}.decRes`] = (s, v) => J(a[`decode${P}Response`](s.method, s.path, s.status, v));
}
table.c.req["w3.encReqP"] = (s, v) => J(w3.encodeTeamProtocolV3WebRtcHttpRequest(s.method, s.path, v, { preserveSemanticTags: true }));
table.c.res["w3.encResP"] = (s, v) => J(w3.encodeTeamProtocolV3WebRtcHttpResponse(s.method, s.path, s.status, v, { preserveSemanticTags: true }));
table.w.req["w3.decReqP"] = (s, v) => J(w3.decodeTeamProtocolV3WebRtcHttpRequest(s.method, s.path, v, { preserveSemanticTags: true }));
table.c.req["w8.encReqM"] = (s, v) => J(w8.encodeTeamProtocolV8WebRtcHttpRequest(s.method, s.path, v, { agentCreateModel: true, preserveSemanticTags: true }));
table.w.req["w8.decReqM"] = (s, v) => J(w8.decodeTeamProtocolV8WebRtcHttpRequest(s.method, s.path, v, { agentCreateModel: true }));
table.c.res["w8.encResX"] = (s, v) => J(w8.encodeTeamProtocolV8WebRtcHttpResponse(s.method, s.path, s.status, v, ALL));
table.c.req["w9.encReq"] = (s, v) => J(w9.encodeTeamProtocolV9WebRtcHttpRequest(s.method, s.path, v));
table.c.req["w9.encReqM"] = (s, v) => J(w9.encodeTeamProtocolV9WebRtcHttpRequest(s.method, s.path, v, { agentCreateModel: true }));
table.w.req["w9.decReq"] = (s, v) => J(w9.decodeTeamProtocolV9WebRtcHttpRequest(s.method, s.path, v));
table.w.res["w9.decRes"] = (s, v) => J(w9.decodeTeamProtocolV9WebRtcHttpResponse(s.method, s.path, s.status, v));
table.w.res["w10.decRes"] = (s, v) => J(w10.decodeTeamProtocolV10WebRtcHttpResponse(s.method, s.path, s.status, v));
for (const n of [1, 3, 8, 9, 10]) {
  const c = teamHttpCodec(n);
  table.c.req[`h${n}.encReq`] = (s, v) => c.encodeRequest(s.method, s.path, v, { agentCreateModel: true });
  table.c.res[`h${n}.encRes`] = (s, v) => c.encodeResponse(s.method, s.path, s.status, v, n >= 8 ? ALL : {});
  table.w.req[`h${n}.decReq`] = (s, v) => J(c.decodeRequest(s.method, s.path, v, { agentCreateModel: true, preserveSemanticTags: true }));
  table.w.res[`h${n}.decRes`] = (s, v) => J(c.decodeResponse(s.method, s.path, s.status, v));
}
for (const n of [4, 5, 6, 7]) {
  const c = teamHttpCodec(n);
  table.c.res[`h${n}.encRes`] = (s, v) => c.encodeResponse(s.method, s.path, s.status, v, n >= 7 ? ALL : {});
  table.w.res[`h${n}.decRes`] = (s, v) => J(c.decodeResponse(s.method, s.path, s.status, v));
}
const core = record(table, Number(process.env.CORE ?? 1), SAMPLES);
const features = record(table, Number(process.env.MAX ?? 3), [...FEATURE_SAMPLES, ...EXTRA]);
const offset = core.samples.length;
const samples = [...core.samples, ...features.samples];
const cases = [...core.cases, ...features.cases.map((c: any) => ({ ...c, s: c.s + offset }))];
save(join(import.meta.dir, "..", "fixtures", "adapter-webrtc.json"), { samples, cases });
console.log("webrtc samples", samples.length, "cases", cases.length);
