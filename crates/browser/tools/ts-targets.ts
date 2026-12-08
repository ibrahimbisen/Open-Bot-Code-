// Reference run of the REAL TS target lookups (describeTargetCandidates, visibleTextObjectMatches, semanticAxMatches)
// against a Chrome the Rust crate launched. Usage (repo root): bun run --tsconfig-override crates/browser/tools/tsconfig.json crates/browser/tools/ts-targets.ts <browserWsUrl> <targetId> <outFile>
import { Effect } from "effect";
import {
  collectBoundedSnapshot,
  describeTargetCandidates,
  semanticAxMatches,
  visibleTextObjectMatches,
} from "../../../src/backend/browser-cdp-snapshot";

const [wsUrl, targetId, outFile] = process.argv.slice(2) as [string, string, string];
const ws = new WebSocket(wsUrl);
let next = 1;
const pending = new Map<number, { ok: (v: any) => void; fail: (e: Error) => void }>();
ws.onmessage = (m) => {
  const v = JSON.parse(String(m.data));
  const p = pending.get(v.id);
  if (!p) return;
  pending.delete(v.id);
  v.error ? p.fail(new Error(v.error.message)) : p.ok(v.result ?? {});
};
await new Promise((r) => (ws.onopen = r as any));
const raw = (method: string, params: any = {}, sessionId?: string) =>
  new Promise<any>((ok, fail) => {
    const id = next++;
    pending.set(id, { ok, fail });
    ws.send(JSON.stringify({ id, method, params, ...(sessionId ? { sessionId } : {}) }));
  });
const { sessionId } = await raw("Target.attachToTarget", { targetId, flatten: true });
const send = ((method: string, params: any = {}) =>
  Effect.tryPromise({ try: () => raw(method, params, sessionId), catch: (e) => e as Error })) as any;
const run = <T>(effect: any) => Effect.runPromise(effect) as Promise<T>;
const snap: any = await run(collectBoundedSnapshot(send, [{}], 1, true));
const ids: number[] = [...snap.targets.values()].map((t: any) => t.backendNodeId);
const described = await run<any[]>(describeTargetCandidates(send, undefined, ids));
const label = async (objectId: string) => {
  const d: any = await raw("DOM.describeNode", { objectId, depth: 0 }, sessionId);
  const attrs: string[] = d.node.attributes ?? [];
  const at = attrs.indexOf("aria-label");
  return at >= 0 ? attrs[at + 1] : (d.node.attributes ?? []).join(",") || d.node.localName;
};
const visible = async (text: string, exact: boolean) => {
  const objectIds = await run<string[]>(
    visibleTextObjectMatches(send, {}, { kind: "text", text, exact } as any, undefined, 5),
  );
  return Promise.all(objectIds.map(label));
};
const semantic = await run<any[]>(
  semanticAxMatches(send, {}, { kind: "role", role: "button", name: "buy", exact: false } as any, false, undefined, 5),
);
await Bun.write(
  outFile,
  JSON.stringify(
    {
      described,
      visibleBuy: await visible("buy", false),
      visibleExact: await visible("checkout now", true),
      semantic: semantic.map((m) => ({ role: m.role, name: m.name })),
    },
    null,
    2,
  ),
);
ws.close();
process.exit(0);
