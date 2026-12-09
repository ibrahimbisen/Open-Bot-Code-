// Reference run of the REAL TS engine (`BrowserCdpEngine`, src/backend/browser-cdp.ts) against a Chrome that the Rust
// crate launched, through a fake WebContents whose debugger talks CDP over the browser WebSocket (flattened sessions).
// Usage (repo root, bun): bun run --tsconfig-override crates/browser/tools/tsconfig.json crates/browser/tools/ts-engine.ts <browserWsUrl> <targetId> <scenario.json> <outFile>
// Scenario: { steps: [ {op:"snapshot"} | {op:"hover"|"click"|"setChecked"|"type"|"select"|"eval"|"wait", find?:{role,name,nth?,frame?}, ...} ] }.
import { EventEmitter } from "node:events";
import { Cause, Effect, Exit } from "effect";
import { BrowserCdpEngine } from "../../../src/backend/browser-cdp";

const [wsUrl, targetId, scenarioFile, outFile] = process.argv.slice(2) as [string, string, string, string];
const scenario = JSON.parse(await Bun.file(scenarioFile).text());
const ws = new WebSocket(wsUrl);
let next = 1;
const pending = new Map<number, { ok: (v: any) => void; fail: (e: Error) => void }>();
const debuggerEvents = new EventEmitter();
let pageSession = "";
ws.onmessage = (m) => {
  const v = JSON.parse(String(m.data));
  if (v.id === undefined) {
    // Electron reports the page session as no session id.
    debuggerEvents.emit("message", {}, v.method, v.params, v.sessionId === pageSession ? "" : v.sessionId);
    return;
  }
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

// Like Electron: detaching drops the session (and its frame sessions); attaching makes a new one, so frames attach again.
let attached = false;
let attaching: Promise<void> = Promise.resolve();
const fakeDebugger = Object.assign(debuggerEvents, {
  isAttached: () => attached,
  attach: () => {
    attached = true;
    attaching = raw("Target.attachToTarget", { targetId, flatten: true }).then((r) => {
      pageSession = r.sessionId;
    });
  },
  detach: () => {
    attached = false;
    const old = pageSession;
    attaching = attaching.then(() => raw("Target.detachFromTarget", { sessionId: old }).then(() => undefined));
  },
  sendCommand: async (method: string, params: any = {}, sessionId?: string) => {
    await attaching;
    return raw(method, params, sessionId || pageSession);
  },
});
let lastClip: any;
const contentsEvents = new EventEmitter();
const state = { url: "", title: "" };
const contents: any = Object.assign(contentsEvents, {
  debugger: fakeDebugger,
  isDestroyed: () => false,
  isCrashed: () => false,
  isLoading: () => false,
  getURL: () => state.url,
  getTitle: () => state.title,
  getZoomFactor: () => 1,
  // The element clip the engine asks for (view coordinates, like Electron's `capturePage(rect)`).
  capturePage: async (clip?: any) => {
    if (!clip) throw new Error("no capture");
    lastClip = clip;
    return { getSize: () => ({ width: clip.width, height: clip.height }) };
  },
});
({ sessionId: pageSession } = await raw("Target.attachToTarget", { targetId, flatten: true }));
const helperSession = pageSession; // used for the page evaluations below; the engine attaches its own
const evaluate = async (expression: string) => {
  const r = await raw("Runtime.evaluate", { expression, returnByValue: true, awaitPromise: true }, helperSession);
  return r.result?.value;
};
const refresh = async () => {
  state.url = String(await evaluate("location.href"));
  state.title = String(await evaluate("document.title"));
};
await refresh();

const engine = new BrowserCdpEngine(contents);
// Failures are BrowserOperationError({ cause: Error }): report the inner message like the tool result does.
const run = async <T>(effect: any): Promise<T> => {
  const exit: any = await Effect.runPromiseExit(effect);
  if (Exit.isSuccess(exit)) return exit.value as T;
  let error: any = Cause.squash(exit.cause);
  while (error?.cause instanceof Error || (error?.cause && typeof error.cause === "object" && "message" in error.cause))
    error = error.cause;
  throw new Error(String(error?.message ?? error));
};
const environment = {
  viewport: { mode: "fill", width: 1280, height: 800, deviceScaleFactor: 1, preset: null },
  colorScheme: "system",
  reducedMotion: false,
};
let revision = 0;
let elements: any[] = [];
const view = (e: any) => ({
  ref: String(e.ref).split(":").slice(1, 2)[0] === "main" ? "main" : "frame",
  role: e.role,
  name: e.name,
  description: e.description,
  tag: e.tag,
  value: e.value,
  disabled: e.disabled,
  states: e.states,
  frame: e.frame ? { url: String(e.frame.url).replace(/:\d+/g, ":PORT") } : null,
});
const snapshot = async () => {
  revision += 1;
  const r: any = await run(
    engine.snapshot({ tabId: "t", revision, environment, diagnostics: [], actions: [], deadline: Date.now() + 20_000 }),
  );
  elements = r.snapshot.elements;
  return { text: r.snapshot.text, truncated: r.snapshot.truncated, elements: elements.map(view) };
};
const find = (f: any) => {
  const hits = elements.filter(
    (e) => e.role === f.role && e.name === f.name && (!f.frame || (e.frame?.url ?? "").includes(f.frame)),
  );
  const e = hits[f.nth ?? 0];
  if (!e) throw new Error(`scenario: no element ${JSON.stringify(f)}`);
  return { kind: "ref", ref: e.ref, revision };
};
// A step names its target either with `find` (a ref from the last snapshot) or with `target` (a BrowserTarget as the tools send it).
const targetOf = (step: any) => (step.target ? step.target : step.find ? find(step.find) : undefined);
const out: any[] = [];
for (const step of scenario.steps) {
  const rec: any = { ...step };
  // `deadlineMs`: the operation deadline relative to now (negative = already over), like `runTabAction`'s 10 s.
  const deadline = step.deadlineMs === undefined ? undefined : Date.now() + step.deadlineMs;
  try {
    switch (step.op) {
      case "snapshot":
        rec.result = await snapshot();
        break;
      case "hover":
        await run(engine.hover(targetOf(step), deadline));
        break;
      case "click":
        await run(engine.click(targetOf(step), {}, deadline));
        break;
      case "setChecked":
        await run(engine.setChecked(targetOf(step), step.checked, deadline));
        break;
      case "type":
        await run(
          engine.type(
            targetOf(step),
            step.text,
            { mode: step.mode ?? "replace", ...(step.submit ? { submit: true } : {}) },
            deadline,
          ),
        );
        break;
      case "select":
        await run(engine.selectOption(targetOf(step), step.values, deadline));
        break;
      case "scroll":
        await run(engine.scroll(targetOf(step), step.dx ?? 0, step.dy ?? 0, deadline));
        break;
      case "press":
        await run(engine.press(step.key, targetOf(step), deadline));
        break;
      case "drag":
        await run(
          engine.drag(step.from.kind ? step.from : find(step.from), step.to.kind ? step.to : find(step.to), deadline),
        );
        break;
      case "waitFor":
        await run(
          engine.waitFor({ target: step.target, text: step.text, url: step.url, state: step.state }, step.timeoutMs),
        );
        break;
      case "screenshot":
        lastClip = undefined;
        await run(engine.screenshot(targetOf(step), deadline));
        rec.clip = lastClip ?? null;
        break;
      case "clickTargetAt":
        rec.result = await run(engine.clickTargetAt(step.x, step.y, step.inPage !== false));
        break;
      case "focus":
        rec.result = (await run<any>(engine.pageStatus())).focus;
        break;
      case "eval":
        rec.result = await evaluate(step.expression);
        break;
      case "wait":
        await new Promise((r) => setTimeout(r, step.ms));
        break;
      default:
        throw new Error(`scenario: unknown op ${step.op}`);
    }
    rec.ok = true;
  } catch (e: any) {
    rec.ok = false;
    rec.error = String(e?.message ?? e);
  }
  if (!["snapshot", "eval", "wait", "waitFor", "focus", "screenshot", "clickTargetAt"].includes(step.op)) {
    await new Promise((r) => setTimeout(r, 150));
    rec.log = await evaluate("JSON.stringify(window.__log || [])");
  }
  out.push(rec);
}
await run(engine.destroy());
await Bun.write(outFile, JSON.stringify({ scenario: scenario.name, steps: out }, null, 2));
ws.close();
process.exit(0);
