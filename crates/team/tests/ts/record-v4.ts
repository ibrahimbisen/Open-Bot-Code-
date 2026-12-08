// Records the version adapters v4..v8 (feature routes and the base routes behind them) into
// crates/team/tests/fixtures/adapter-v4.json. Run: bun crates/team/tests/ts/record-v4.ts
import "./tz-patch";
import { join } from "node:path";
import { toWireAgentKeys, toWireAgentKeysObjectForPath } from "../../../../packages/contracts/src/team-protocol/current-agent-keys";
import * as a4 from "../../../../packages/contracts/src/team-protocol/v4-adapter";
import * as a5 from "../../../../packages/contracts/src/team-protocol/v5-adapter";
import * as a6 from "../../../../packages/contracts/src/team-protocol/v6-adapter";
import * as a7 from "../../../../packages/contracts/src/team-protocol/v7-adapter";
import * as a8 from "../../../../packages/contracts/src/team-protocol/v8-adapter";
import { record, save, type FnTable } from "./adapter-lib";
import { SAMPLES } from "./adapter-samples";
import { FEATURE_SAMPLES } from "./adapter-samples-features";

const VERSIONS: [number, any][] = [
  [4, a4],
  [5, a5],
  [6, a6],
  [7, a7],
  [8, a8],
];
const ALL = { historyExtent: true, uiBlocks: true, subagents: true, promptMultiSelect: true, videoGeneration: true, usageTertiary: true, usageGroups: true, usageReadFailed: true, agentPendingRuntime: true, memoryChanges: true };
const keys = (sample: any, value: any) =>
  JSON.stringify(value && typeof value === "object" && !Array.isArray(value) ? toWireAgentKeysObjectForPath(sample.path, value) : toWireAgentKeys(value));

for (const [n, adapter] of VERSIONS) {
  const P = `TeamProtocolV${n}CurrentHttp`;
  const table: FnTable = {
    // the wire value of a sample: what the real encoder writes, else only the agent keys translated
    toWire: (sample, value) => {
      try {
        const text = sample.kind === "req" ? adapter[`encode${P}Request`](sample.method, sample.path, value) : adapter[`encode${P}Response`](sample.method, sample.path, sample.status, value);
        if (typeof text === "string") return text;
      } catch {}
      return keys(sample, value);
    },
    c: { req: {}, res: {} },
    w: { req: {}, res: {} },
  };
  const J = JSON.stringify;
  const fn = (name: string) => adapter[`${name}${P}`.replace(/^(encode|decode)(.*)$/, "$1$2")];
  void fn;
  table.c.req[`v${n}.encReq`] = (s, v) => adapter[`encode${P}Request`](s.method, s.path, v);
  table.c.req[`v${n}.encReqP`] = (s, v) => adapter[`encode${P}Request`](s.method, s.path, v, { preserveSemanticTags: true });
  table.c.req[`v${n}.encReqM`] = (s, v) => adapter[`encode${P}Request`](s.method, s.path, v, { agentCreateModel: true });
  table.c.res[`v${n}.encRes`] = (s, v) => adapter[`encode${P}Response`](s.method, s.path, s.status, v);
  table.c.res[`v${n}.encResP`] = (s, v) => adapter[`encode${P}Response`](s.method, s.path, s.status, v, { preserveSemanticTags: true });
  if (n >= 7) {
    table.c.res[`v${n}.encResX`] = (s, v) => adapter[`encode${P}Response`](s.method, s.path, s.status, v, ALL);
    table.c.res[`v${n}.encResH`] = (s, v) => adapter[`encode${P}Response`](s.method, s.path, s.status, v, { historyExtent: true, subagents: true });
  }
  if (n >= 8) {
    table.c.res[`v${n}.encResQ`] = (s, v) => adapter[`encode${P}Response`](s.method, s.path, s.status, v, { queueHold: true });
    table.c.res[`v${n}.encResS`] = (s, v) => adapter[`encode${P}Response`](s.method, s.path, s.status, v, { queueHold: true, queueHoldSignIn: true, usageGroups: true });
  }
  table.w.req[`v${n}.decReq`] = (s, v) => J(adapter[`decode${P}Request`](s.method, s.path, v));
  table.w.req[`v${n}.decReqP`] = (s, v) => J(adapter[`decode${P}Request`](s.method, s.path, v, { preserveSemanticTags: true }));
  table.w.req[`v${n}.decReqM`] = (s, v) => J(adapter[`decode${P}Request`](s.method, s.path, v, { agentCreateModel: true }));
  table.w.res[`v${n}.decRes`] = (s, v) => J(adapter[`decode${P}Response`](s.method, s.path, s.status, v));
  const core = record(table, Number(process.env.CORE ?? 3), SAMPLES);
  const features = record(table, Number(process.env.MAX ?? 24), FEATURE_SAMPLES);
  const offset = core.samples.length;
  const samples = [...core.samples, ...features.samples];
  const cases = [...core.cases, ...features.cases.map((c: any) => ({ ...c, s: c.s + offset }))];
  save(join(import.meta.dir, "..", "fixtures", `adapter-v${n}.json`), { samples, cases });
  console.log(`v${n}`, "samples", samples.length, "cases", cases.length);
  console.log("core base failures (provider-aware rejects, expected)", core.failedBases.length);
  for (const failed of features.failedBases.slice(0, 60)) console.log("FEATURE BASE FAILS", failed);
}
