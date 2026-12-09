// Records the v1 and provider-aware (v4..v8 base) event codecs into crates/team/tests/fixtures/adapter-events-base.json.
// Run: NOPAD=1 MAX=60 bun crates/team/tests/ts/record-events-base.ts
import { join } from "node:path";
import { toWireAgentKeys } from "../../../../packages/contracts/src/team-protocol/current-agent-keys";
import { decodeTeamProtocolV1Event, encodeTeamProtocolV1Event } from "../../../../packages/contracts/src/team-protocol/v1";
import * as b4 from "../../../../packages/contracts/src/team-protocol/v4-base";
import * as b5 from "../../../../packages/contracts/src/team-protocol/v5-base";
import * as b6 from "../../../../packages/contracts/src/team-protocol/v6-base";
import * as b7 from "../../../../packages/contracts/src/team-protocol/v7-base";
import * as b8 from "../../../../packages/contracts/src/team-protocol/v8-base";
import { record, save, type FnTable } from "./adapter-lib";

import { S } from "./event-samples";

const table: FnTable = { toWire: (_s, v) => JSON.stringify(toWireAgentKeys(v as any)), c: { req: {}, res: {} }, w: { req: {}, res: {} } };
const show = (r: any) => JSON.stringify(r);
table.w.res["v1.dec"] = (_s, v) => show(decodeTeamProtocolV1Event(v));
table.w.res["v1.enc"] = (_s, v) => show(encodeTeamProtocolV1Event(v as any));
for (const [n, base] of [[4, b4], [5, b5], [6, b6], [7, b7], [8, b8]] as const) {
  table.w.res[`v${n}.dec`] = (_s, v) => show((base as any)[`decodeTeamProtocolV${n}BaseEvent`](v));
  table.w.res[`v${n}.enc`] = (_s, v) => show((base as any)[`encodeTeamProtocolV${n}BaseEvent`](v));
}
const out = record(table, Number(process.env.MAX ?? 60), S);
save(join(import.meta.dir, "..", "fixtures", "adapter-events-base.json"), { samples: out.samples, cases: out.cases });
console.log("samples", out.samples.length, "cases", out.cases.length);
for (const failed of out.failedBases.slice(0, 40)) console.log("BASE FAILS", failed);
