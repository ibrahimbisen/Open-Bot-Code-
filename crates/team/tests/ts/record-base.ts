// Records the provider-aware base codecs of protocol v4..v8 and their current adapters into
// crates/team/tests/fixtures/adapter-base.json. Run: bun crates/team/tests/ts/record-base.ts
import { join } from "node:path";
import { toWireAgentKeys, toWireAgentKeysObjectForPath } from "../../../../packages/contracts/src/team-protocol/current-agent-keys";
import * as b4 from "../../../../packages/contracts/src/team-protocol/v4-base";
import * as b5 from "../../../../packages/contracts/src/team-protocol/v5-base";
import * as b6 from "../../../../packages/contracts/src/team-protocol/v6-base";
import * as b7 from "../../../../packages/contracts/src/team-protocol/v7-base";
import * as b8 from "../../../../packages/contracts/src/team-protocol/v8-base";
import * as a4 from "../../../../packages/contracts/src/team-protocol/v4-base-adapter";
import * as a5 from "../../../../packages/contracts/src/team-protocol/v5-base-adapter";
import * as a6 from "../../../../packages/contracts/src/team-protocol/v6-base-adapter";
import * as a7 from "../../../../packages/contracts/src/team-protocol/v7-base-adapter";
import * as a8 from "../../../../packages/contracts/src/team-protocol/v8-base-adapter";
import { record, save, type Fn, type FnTable } from "./adapter-lib";

const toWire = (sample: any, value: any) =>
  JSON.stringify(value && typeof value === "object" && !Array.isArray(value) ? toWireAgentKeysObjectForPath(sample.path, value) : toWireAgentKeys(value));

const versions: [number, any, any][] = [
  [4, b4, a4],
  [5, b5, a5],
  [6, b6, a6],
  [7, b7, a7],
  [8, b8, a8],
];
const table: FnTable = { toWire, c: { req: {}, res: {} }, w: { req: {}, res: {} } };
for (const [n, base, adapter] of versions) {
  const B = `V${n}Base`;
  const call = (module: any, name: string): any => module[`${name}`];
  table.c.req[`v${n}.encReq`] = (s, v) => call(adapter, `encodeTeamProtocol${B}CurrentHttpRequest`)(s.method, s.path, v);
  table.c.res[`v${n}.encRes`] = (s, v) => call(adapter, `encodeTeamProtocol${B}CurrentHttpResponse`)(s.method, s.path, s.status, v);
  table.w.req[`v${n}.req`] = (s, v) => JSON.stringify(call(base, `decodeTeamProtocol${B}HttpRequest`)(s.method, s.path, v));
  table.w.res[`v${n}.res`] = (s, v) => JSON.stringify(call(base, `decodeTeamProtocol${B}HttpResponse`)(s.method, s.path, s.status, v));
  table.w.req[`v${n}.decReq`] = (s, v) => JSON.stringify(call(adapter, `decodeTeamProtocol${B}CurrentHttpRequest`)(s.method, s.path, v));
  table.w.res[`v${n}.decRes`] = (s, v) => JSON.stringify(call(adapter, `decodeTeamProtocol${B}CurrentHttpResponse`)(s.method, s.path, s.status, v));
}
void ({} as Fn);
const data = record(table, Number(process.env.MAX ?? 40));
save(join(import.meta.dir, "..", "fixtures", "adapter-base.json"), { samples: data.samples, cases: data.cases });
console.log("samples", data.samples.length, "cases", data.cases.length);
for (const failed of data.failedBases.slice(0, 30)) console.log("BASE FAILS", failed);
