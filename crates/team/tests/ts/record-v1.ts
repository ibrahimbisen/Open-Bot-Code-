// Records the v1 HTTP codec and the v1 current adapter into crates/team/tests/fixtures/adapter-v1.json.
// Run: bun crates/team/tests/ts/record-v1.ts
import { join } from "node:path";
import { toWireAgentKeys, toWireAgentKeysObjectForPath } from "../../../../packages/contracts/src/team-protocol/current-agent-keys";
import { decodeTeamProtocolV1HttpRequest, decodeTeamProtocolV1HttpResponse } from "../../../../packages/contracts/src/team-protocol/v1";
import {
  decodeTeamProtocolV1CurrentHttpRequest,
  decodeTeamProtocolV1CurrentHttpResponse,
  encodeTeamProtocolV1CurrentHttpRequest,
  encodeTeamProtocolV1CurrentHttpResponse,
} from "../../../../packages/contracts/src/team-protocol/v1-adapter";
import { record, save, type FnTable } from "./adapter-lib";

const toWire = (sample: any, value: any) =>
  JSON.stringify(value && typeof value === "object" && !Array.isArray(value) ? toWireAgentKeysObjectForPath(sample.path, value) : toWireAgentKeys(value));

const table: FnTable = {
  toWire,
  c: {
    req: {
      "cur.encReq": (s, v) => encodeTeamProtocolV1CurrentHttpRequest(s.method, s.path, v),
      "cur.encReqP": (s, v) => encodeTeamProtocolV1CurrentHttpRequest(s.method, s.path, v, { preserveSemanticTags: true }),
    },
    res: {
      "cur.encRes": (s, v) => encodeTeamProtocolV1CurrentHttpResponse(s.method, s.path, s.status, v),
      "cur.encResP": (s, v) => encodeTeamProtocolV1CurrentHttpResponse(s.method, s.path, s.status, v, { preserveSemanticTags: true }),
    },
  },
  w: {
    req: {
      "v1.req": (s, v) => JSON.stringify(decodeTeamProtocolV1HttpRequest(s.method, s.path, v)),
      "cur.decReq": (s, v) => JSON.stringify(decodeTeamProtocolV1CurrentHttpRequest(s.method, s.path, v)),
    },
    res: {
      "v1.res": (s, v) => JSON.stringify(decodeTeamProtocolV1HttpResponse(s.method, s.path, s.status, v)),
      "cur.decRes": (s, v) => JSON.stringify(decodeTeamProtocolV1CurrentHttpResponse(s.method, s.path, s.status, v)),
    },
  },
};

const data = record(table, Number(process.env.MAX ?? 250));
save(join(import.meta.dir, "..", "fixtures", "adapter-v1.json"), { samples: data.samples, cases: data.cases });
console.log("samples", data.samples.length, "cases", data.cases.length);
for (const failed of data.failedBases) console.log("BASE FAILS", failed);
