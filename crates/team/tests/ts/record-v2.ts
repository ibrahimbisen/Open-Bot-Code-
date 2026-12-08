// Records the v2 (WebRTC) HTTP adapter into crates/team/tests/fixtures/adapter-v2.json.
// Run: bun crates/team/tests/ts/record-v2.ts
import { join } from "node:path";
import { toWireAgentKeys, toWireAgentKeysObjectForPath } from "../../../../packages/contracts/src/team-protocol/current-agent-keys";
import {
  decodeTeamProtocolV2CurrentHttpRequest,
  decodeTeamProtocolV2CurrentHttpResponse,
  encodeTeamProtocolV2CurrentHttpRequest,
  encodeTeamProtocolV2CurrentHttpResponse,
} from "../../../../packages/contracts/src/team-protocol/v2-adapter";
import { record, save, type FnTable } from "./adapter-lib";

const toWire = (sample: any, value: any) =>
  JSON.stringify(value && typeof value === "object" && !Array.isArray(value) ? toWireAgentKeysObjectForPath(sample.path, value) : toWireAgentKeys(value));
const J = JSON.stringify;
const table: FnTable = {
  toWire,
  c: {
    req: {
      "v2.encReq": (s, v) => J(encodeTeamProtocolV2CurrentHttpRequest(s.method, s.path, v)),
      "v2.encReqP": (s, v) => J(encodeTeamProtocolV2CurrentHttpRequest(s.method, s.path, v, { preserveSemanticTags: true })),
    },
    res: {
      "v2.encRes": (s, v) => J(encodeTeamProtocolV2CurrentHttpResponse(s.method, s.path, s.status, v)),
      "v2.encResP": (s, v) => J(encodeTeamProtocolV2CurrentHttpResponse(s.method, s.path, s.status, v, { preserveSemanticTags: true })),
    },
  },
  w: {
    req: {
      "v2.decReq": (s, v) => J(decodeTeamProtocolV2CurrentHttpRequest(s.method, s.path, v)),
      "v2.decReqP": (s, v) => J(decodeTeamProtocolV2CurrentHttpRequest(s.method, s.path, v, { preserveSemanticTags: true })),
    },
    res: { "v2.decRes": (s, v) => J(decodeTeamProtocolV2CurrentHttpResponse(s.method, s.path, s.status, v)) },
  },
};
const data = record(table, Number(process.env.MAX ?? 30));
save(join(import.meta.dir, "..", "fixtures", "adapter-v2.json"), { samples: data.samples, cases: data.cases });
console.log("samples", data.samples.length, "cases", data.cases.length);
for (const failed of data.failedBases.slice(0, 20)) console.log("BASE FAILS", failed);
