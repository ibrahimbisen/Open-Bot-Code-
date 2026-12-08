// Records the v3 version adapter into crates/team/tests/fixtures/adapter-v3.json. Run: bun crates/team/tests/ts/record-v3.ts
import "./tz-patch";
import { join } from "node:path";
import { toWireAgentKeys, toWireAgentKeysObjectForPath } from "../../../../packages/contracts/src/team-protocol/current-agent-keys";
import * as a3 from "../../../../packages/contracts/src/team-protocol/v3-adapter";
import { record, save, type FnTable } from "./adapter-lib";
import { SAMPLES } from "./adapter-samples";
import { FEATURE_SAMPLES } from "./adapter-samples-features";

const P = "TeamProtocolV3CurrentHttp";
const J = JSON.stringify;
const keys = (sample: any, value: any) =>
  J(value && typeof value === "object" && !Array.isArray(value) ? toWireAgentKeysObjectForPath(sample.path, value) : toWireAgentKeys(value));
const adapter: any = a3;
const table: FnTable = {
  toWire: (sample, value) => {
    try {
      const text = sample.kind === "req" ? adapter[`encode${P}Request`](sample.method, sample.path, value) : adapter[`encode${P}Response`](sample.method, sample.path, sample.status, value);
      if (typeof text === "string") return text;
    } catch {}
    return keys(sample, value);
  },
  c: {
    req: {
      "v3.encReq": (s, v) => adapter[`encode${P}Request`](s.method, s.path, v),
      "v3.encReqP": (s, v) => adapter[`encode${P}Request`](s.method, s.path, v, { preserveSemanticTags: true }),
    },
    res: {
      "v3.encRes": (s, v) => adapter[`encode${P}Response`](s.method, s.path, s.status, v),
      "v3.encResP": (s, v) => adapter[`encode${P}Response`](s.method, s.path, s.status, v, { preserveSemanticTags: true }),
    },
  },
  w: {
    req: {
      "v3.decReq": (s, v) => J(adapter[`decode${P}Request`](s.method, s.path, v)),
      "v3.decReqP": (s, v) => J(adapter[`decode${P}Request`](s.method, s.path, v, { preserveSemanticTags: true })),
    },
    res: { "v3.decRes": (s, v) => J(adapter[`decode${P}Response`](s.method, s.path, s.status, v)) },
  },
};
const core = record(table, Number(process.env.CORE ?? 3), SAMPLES);
const features = record(table, Number(process.env.MAX ?? 16), FEATURE_SAMPLES);
const offset = core.samples.length;
const samples = [...core.samples, ...features.samples];
const cases = [...core.cases, ...features.cases.map((c: any) => ({ ...c, s: c.s + offset }))];
save(join(import.meta.dir, "..", "fixtures", "adapter-v3.json"), { samples, cases });
console.log("v3 samples", samples.length, "cases", cases.length);
