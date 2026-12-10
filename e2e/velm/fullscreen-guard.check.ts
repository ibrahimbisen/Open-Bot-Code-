// The full-screen safety rule, tested without any window or app (`node node_modules/tsx/dist/cli.mjs
// e2e/velm/fullscreen-guard.check.ts`, through heavy.sh):
// 1. The 7b/7c checks of both drivers (`fullScreenCheck` in `qa.ts`) run only with QA_FULLSCREEN=1 exactly.
// 2. The Electron driver's start hook (`electron-hook.ts`), run against a fake `electron`: without QA_FULLSCREEN=1 it
//    answers no to every "fullscreen" question before the app's handler sees it, also when the app sets no handler;
//    other permissions still go to the app's handler; with full screen allowed, the app's handler answers.
import assert from "node:assert/strict";
import vm from "node:vm";
import { startHook } from "./electron-hook";
import { fullScreenCheck, fullScreenChecksOn, results } from "./qa";

const saved = process.env.QA_FULLSCREEN;
delete process.env.QA_FULLSCREEN;
assert.equal(fullScreenChecksOn(), false, "off without the variable");
for (const value of ["0", "true", "yes", " 1", ""]) {
  assert.equal(fullScreenChecksOn({ QA_FULLSCREEN: value }), false, `off for ${JSON.stringify(value)}`);
}
assert.equal(fullScreenChecksOn({ QA_FULLSCREEN: "1" }), true, "on with 1");
let ran = 0;
assert.equal(
  await fullScreenCheck("7b: probe", async () => {
    ran += 1;
  }),
  true,
);
assert.equal(ran, 0, "a full-screen check did not run without the variable");
assert.equal(results.length, 0, "a skipped check records no result");
process.env.QA_FULLSCREEN = "1";
await fullScreenCheck("7b: probe", async () => {
  ran += 1;
});
assert.equal(ran, 1, "it runs with QA_FULLSCREEN=1");
if (saved === undefined) delete process.env.QA_FULLSCREEN;
else process.env.QA_FULLSCREEN = saved;

type Callback = (granted: boolean) => void;
type RequestHandler = (contents: unknown, permission: string, callback: Callback, details: unknown) => void;

async function run(allowFullScreen: boolean) {
  let installed: RequestHandler | null = null;
  let ready: () => void = () => undefined;
  const whenReady = new Promise<void>((resolve) => {
    ready = resolve;
  });
  class FakeWindow {}
  const session = {
    defaultSession: {
      setPermissionRequestHandler(handler: RequestHandler | null) {
        installed = handler;
      },
      setPermissionCheckHandler() {},
    },
  };
  const electron = {
    app: { whenReady: () => whenReady, on() {}, focus() {}, dock: undefined },
    BrowserWindow: FakeWindow,
    Notification: class {},
    session,
    shell: {},
  };
  const context = vm.createContext({
    require: (name: string) => (name === "electron" ? electron : assert.fail(`unexpected require ${name}`)),
    process: { execPath: "", platform: "linux" },
  });
  context.globalThis = context;
  assert.equal(vm.runInContext(startHook("/launcher", allowFullScreen), context), true);
  ready();
  await whenReady;
  await new Promise((resolve) => setImmediate(resolve));
  const ask = (permission: string) =>
    new Promise<boolean>((resolve) => {
      if (!installed) throw new Error("no handler installed");
      installed({}, permission, resolve, { requestingUrl: "codebot-app://app/index.html", isMainFrame: true });
    });
  // Before the app sets its own handler (or when it never does).
  const early = await ask("fullscreen");
  // The app's handler, through the hook's wrapper: grants everything, and records what it was asked.
  const seen: string[] = [];
  session.defaultSession.setPermissionRequestHandler((_c, permission, callback) => {
    seen.push(permission);
    callback(true);
  });
  const late = await ask("fullscreen");
  const media = await ask("media");
  const permissions = String(vm.runInContext("JSON.stringify(globalThis.__velmQa?.permissions)", context));
  return {
    early,
    late,
    media,
    seen,
    permissions,
  };
}

const off = await run(false);
assert.equal(off.early, false, "full screen refused before the app's handler exists");
assert.equal(off.late, false, "full screen refused although the app's handler grants it");
assert.equal(off.media, true, "other permissions still reach the app's handler");
assert.deepEqual(off.seen, ["media"], "the app's handler never saw the full-screen question");
assert.match(
  off.permissions,
  /request fullscreen [^"]* refused-by-qa":2/,
  "both refusals are counted for the safety check",
);
const on = await run(true);
assert.equal(on.late, true, "with QA_FULLSCREEN=1 the app's handler answers");
assert.deepEqual(on.seen, ["fullscreen", "media"]);
process.stdout.write(
  `fullscreen-guard: the gate and the Electron hook ok ${JSON.stringify({ off, on: { late: on.late, seen: on.seen } })}\n`,
);
