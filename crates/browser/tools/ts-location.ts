// Reference run of the REAL TS BrowserLocationRequests over a seeded random scenario; the Rust port replays the same operations.
// Usage (repo root): bun run --tsconfig-override crates/browser/tools/tsconfig.json crates/browser/tools/ts-location.ts crates/browser/tests/golden/location.ts.json
import { writeFileSync } from "node:fs";
import { BrowserLocationRequests, EVERY_LOCATION_OWNER, alwaysLocationKey, locationOrigin, locationOwner } from "../../../src/backend/browser-location";

let seed = 12345;
const rnd = (n: number) => {
  seed = (seed * 1103515245 + 12345) & 0x7fffffff;
  return Math.floor(seed / 65536) % n;
};
const tabs = ["t1", "t2", "t3", "t4"];
const owners = ["agent:a", "agent:b", "thread:c"];
const origins = ["https://x.test", "https://y.test", "http://z.test:8080"];

let log: string[] = [];
const requests = new BrowserLocationRequests((tabId) => log.push(`changed ${tabId}`));
const ops: unknown[] = [];
const trace: unknown[] = [];
let counter = 0;
for (let step = 0; step < 400; step++) {
  const tab = tabs[rnd(tabs.length)] as string;
  const kind = rnd(10);
  log = [];
  let op: Record<string, unknown>;
  let result: unknown = null;
  if (kind <= 2) {
    const owner = owners[rnd(owners.length)] as string;
    const origin = origins[rnd(origins.length)] as string;
    const name = `q${counter++}`;
    op = { op: "ask", tab, owner, origin, name };
    requests.ask(tab, owner, origin, (granted) => log.push(`${name}=${granted}`));
  } else if (kind <= 5) {
    const allow = rnd(3) !== 0;
    const alwaysChoice = rnd(4);
    const always = alwaysChoice === 0 ? EVERY_LOCATION_OWNER : alwaysChoice === 1 ? (owners[rnd(owners.length)] as string) : null;
    const bad = rnd(8) === 0;
    op = { op: "decide", tab, allow, always, bad };
    const id = bad ? "no-such-request" : (requests.request(tab)?.id ?? "no-pending");
    result = requests.decide(tab, id, allow, always);
  } else if (kind === 6) {
    const origin = rnd(4) === 0 ? null : (origins[rnd(origins.length)] as string);
    op = { op: "navigated", tab, origin };
    result = requests.navigated(tab, origin);
  } else if (kind === 7) {
    op = { op: "forget", tab };
    requests.forget(tab);
  } else if (kind === 8) {
    const owner = owners[rnd(owners.length)] as string;
    const origin = origins[rnd(origins.length)] as string;
    op = { op: "allowed", tab, owner, origin };
    result = requests.allowed(tab, owner, origin);
  } else {
    op = { op: "request", tab };
    result = requests.request(tab)?.origin ?? null;
  }
  if (step === 380) {
    // The random operation chosen above already ran; the recording replaces it with a clear and drops its result.
    op = { op: "clear" };
    result = null;
    requests.clear();
  }
  ops.push(op);
  trace.push({ result, log: [...log], request: requests.request(tab)?.origin ?? null });
}
const helpers = {
  key: alwaysLocationKey("agent:a", "https://x.test"),
  origins: ["https://a.test:8443/x?y#z", "file:///x", "not a url", "http://h.test/", "ftp://h.test/"].map((u) => locationOrigin(u)),
  owners: [
    locationOwner({ ownerAgentId: "a", ownerThreadId: "t" }),
    locationOwner({ ownerAgentId: null, ownerThreadId: "t" }),
    locationOwner({ ownerAgentId: null, ownerThreadId: null }),
  ],
};
writeFileSync(process.argv[2] as string, JSON.stringify({ ops, trace, helpers }, null, 1));
console.log(ops.length);
