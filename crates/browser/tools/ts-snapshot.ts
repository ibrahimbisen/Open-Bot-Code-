// Reference run of the REAL TS snapshot code (src/backend/browser-cdp-snapshot.ts) against a Chrome
// that the Rust spike launched. Usage (from repo root): bun run --tsconfig-override crates/browser-spike/tools/tsconfig.json crates/browser-spike/tools/ts-snapshot.ts <browserWsUrl> <targetId> <outFile>
import { Effect } from "effect";
import { collectBoundedSnapshot } from "../../../src/backend/browser-cdp-snapshot";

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
const send = (method: string, params: any = {}) =>
  Effect.tryPromise({ try: () => raw(method, params, sessionId), catch: (e) => e as Error });
const snap: any = await Effect.runPromise(collectBoundedSnapshot(send as any, [{}], 1, true) as any);
const elements = snap.elements.map((e: any) => ({
  role: e.role,
  name: e.name,
  description: e.description,
  tag: e.tag,
  value: e.value,
  disabled: e.disabled,
  states: e.states,
}));
await Bun.write(outFile, JSON.stringify({ text: snap.text, truncated: snap.truncated, elements }, null, 2));
ws.close();
process.exit(0);
