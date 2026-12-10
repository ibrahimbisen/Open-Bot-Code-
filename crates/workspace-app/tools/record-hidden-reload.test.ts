// biome-ignore-all lint: fixture recorder, run by hand.
// Records the hidden reload of the Electron app (`hiddenReload` group): `readHiddenReloadPolicy`, the main window
// watch `followHiddenReload` (`main-window-hidden-reload.ts`) and the `hidden-reload:answer` handler
// (`hidden-reload-handlers.ts`, called through `ipcMain` as Electron does).
//   PATH=<node 24>/bin:$PATH node_modules/.bin/vitest run --config crates/workspace-app/tools/vitest.config.ts
// The watch runs on a fake window with fake timers. Every firing of its timers is a step of the recording (`check` for
// the interval, `answer-timeout` with the number of the request for the answer's time limit), in the order the timers
// fired, so the Rust replay (`crates/tauri-shell/src/ws_groups/hidden_reload.rs`) feeds its state machine the same
// events. Request ids are `request-<n>` (`randomUUID` mocked), the sends and the reloads are recorded with the logs.
import { writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { IPC_ENDPOINTS } from "@codebot/contracts/ipc";
import { afterEach, test, vi } from "vitest";

const hoisted = vi.hoisted(() => ({
  handlers: new Map<string, (event: unknown, payload: unknown) => unknown>(),
  ids: 0,
  effects: [] as unknown[],
  deliver: true,
}));

vi.mock("electron", () => ({
  ipcMain: {
    handle: (channel: string, listener: (event: unknown, payload: unknown) => unknown) =>
      hoisted.handlers.set(channel, listener),
  },
}));
vi.mock("node:crypto", async (original) => ({
  ...(await original<typeof import("node:crypto")>()),
  randomUUID: () => `request-${++hoisted.ids}`,
}));
vi.mock("@codebot/logging", async (original) => {
  const real = await original<typeof import("@codebot/logging")>();
  const line = (level: string) => (message: unknown, fields?: unknown) => {
    const value = fields === undefined ? null : JSON.parse(JSON.stringify(fields));
    if (value && typeof value === "object" && "stack" in value) delete value.stack;
    hoisted.effects.push({ log: level, message, fields: value });
  };
  return {
    ...real,
    createCodeBotLogger: () => ({ debug: line("debug"), info: line("info"), warn: line("warn"), error: line("error") }),
  };
});
vi.mock("../../../src/main/renderer-ipc", () => ({
  sendToRenderer: (_window: unknown, endpoint: { channel: string }, payload: unknown) => {
    hoisted.effects.push({ send: endpoint.channel, payload, delivered: hoisted.deliver });
    return hoisted.deliver;
  },
}));

import { hiddenReloadIpcHandlers } from "../../../src/main/ipc/hidden-reload-handlers";
import {
  followHiddenReload,
  type HiddenReloadPolicy,
  readHiddenReloadPolicy,
} from "../../../src/main/main-window-hidden-reload";

const here = dirname(fileURLToPath(import.meta.url));
const out = join(here, "..", "..", "tauri-shell", "src", "ws_groups", "fixtures", "hidden-reload.json");

afterEach(() => vi.useRealTimers());

/** The state of the fake main window and of the watch's dependencies, as the scenario sets it. */
interface World {
  visible: boolean;
  minimized: boolean;
  destroyed: boolean;
  contentsDestroyed: boolean;
  loading: boolean;
  crashed: boolean;
  audible: boolean;
  devtools: boolean;
  canReload: boolean;
  appBlockers: string[];
  policy: HiddenReloadPolicy | null;
}

type Step =
  | { advance: number }
  | { set: Partial<World> & { deliver?: boolean } }
  | { emit: "show" | "restore" | "focus" | "did-navigate" | "closed" }
  | { answer: unknown }
  | { reloadDone: "resolve" | "reject" };

const PACKAGED = readHiddenReloadPolicy({}, true);
if (!PACKAGED) throw new Error("no packaged policy");
const MINUTE = 60_000;

function devPolicy(env: Record<string, string>): HiddenReloadPolicy {
  const policy = readHiddenReloadPolicy(env, false);
  if (!policy) throw new Error("no dev policy");
  return policy;
}

const FAST = devPolicy({ CODEBOT_DEV_HIDDEN_RELOAD_SECONDS: "2", CODEBOT_DEV_HIDDEN_RELOAD_GAP_SECONDS: "5" });
const ODD = devPolicy({
  CODEBOT_DEV_HIDDEN_RELOAD_SECONDS: "7.3",
  CODEBOT_DEV_HIDDEN_RELOAD_GAP_SECONDS: "11.5",
  CODEBOT_DEV_HIDDEN_RELOAD_LIMIT_MB: "300.5",
});

const ok = (requestId: string, memoryMb: number, blockers: string[] = []) => ({ answer: { requestId, memoryMb, blockers } });
const hide: Step = { set: { visible: false } };

/** Each scenario: its policy at the start (the interval's period comes from it), then its steps. */
const SCENARIOS: Record<string, { policy: HiddenReloadPolicy; steps: Step[] }> = {
  "asks after the hidden time and the gap, then reloads": {
    policy: PACKAGED,
    steps: [
      hide,
      { advance: 29 * MINUTE },
      { advance: MINUTE },
      { advance: 5_000 },
      ok("request-1", 950),
      { advance: 1_000 },
      { reloadDone: "resolve" },
      { emit: "did-navigate" },
      { advance: 31 * MINUTE },
      ok("request-2", 900),
      { reloadDone: "reject" },
      { advance: 6 * MINUTE },
    ],
  },
  "memory under the limit, rounding, late and wrong answers": {
    policy: PACKAGED,
    steps: [
      hide,
      { advance: 30 * MINUTE },
      ok("request-1", 899.4),
      { advance: 5 * MINUTE },
      ok("request-2", 899.5),
      { reloadDone: "resolve" },
      { advance: 5 * MINUTE },
      ok("request-1", 5000),
      ok("request-3", 5000, ["draft", "voice"]),
      ok("request-3", 5000),
      { advance: 5 * MINUTE },
      { advance: 11_000 },
      ok("request-4", 5000),
      { advance: 5 * MINUTE },
      ok("request-6", 5000),
      ok("request-5", 0),
    ],
  },
  "app blockers, audio and developer tools keep the page": {
    policy: PACKAGED,
    steps: [
      { set: { visible: false, appBlockers: ["agents-working", "browser"] } },
      { advance: 30 * MINUTE },
      { advance: 4 * MINUTE },
      { set: { appBlockers: [], audible: true } },
      { advance: MINUTE },
      { set: { audible: false, devtools: true } },
      { advance: 5 * MINUTE },
      { set: { devtools: false } },
      { advance: 5 * MINUTE },
      { set: { appBlockers: ["computer-use"] } },
      ok("request-1", 2000, ["upload"]),
      { advance: 5 * MINUTE },
      { set: { appBlockers: [], audible: true, devtools: true } },
      ok("request-2", 2000),
      { set: { audible: false, devtools: false } },
      { advance: 5 * MINUTE },
      ok("request-3", 2000),
    ],
  },
  "no policy, no reload, a busy page": {
    policy: PACKAGED,
    steps: [
      { set: { visible: false, policy: null } },
      { advance: 31 * MINUTE },
      { set: { policy: PACKAGED, canReload: false } },
      { advance: 2 * MINUTE },
      { set: { canReload: true, loading: true } },
      { advance: MINUTE },
      { set: { loading: false, crashed: true } },
      { advance: MINUTE },
      { set: { crashed: false, contentsDestroyed: true } },
      { advance: MINUTE },
      { set: { contentsDestroyed: false } },
      { advance: MINUTE },
      { set: { canReload: false } },
      ok("request-1", 2000),
      { set: { canReload: true } },
      { advance: 5 * MINUTE },
      { set: { loading: true } },
      ok("request-2", 2000),
      { set: { loading: false } },
      { advance: 5 * MINUTE },
      { set: { crashed: true } },
      ok("request-3", 2000),
      { set: { crashed: false } },
      { advance: 5 * MINUTE },
      { set: { policy: null } },
      ok("request-4", 2000),
      { reloadDone: "resolve" },
    ],
  },
  "a send that fails, shown and minimized windows": {
    policy: PACKAGED,
    steps: [
      { set: { visible: false, deliver: false } },
      { advance: 30 * MINUTE },
      ok("request-1", 2000),
      { set: { deliver: true } },
      { advance: 5 * MINUTE },
      { emit: "focus" },
      ok("request-2", 2000),
      { advance: 9 * MINUTE },
      { advance: MINUTE },
      { advance: MINUTE },
      { emit: "show" },
      { set: { visible: true } },
      { advance: 20 * MINUTE },
      { set: { minimized: true } },
      { advance: 10 * MINUTE },
      { advance: MINUTE },
      { emit: "restore" },
      ok("request-3", 2000),
      { advance: 11 * MINUTE },
      { set: { minimized: false } },
      ok("request-4", 2000),
      { set: { minimized: true } },
      { advance: 15 * MINUTE },
      ok("request-5", 2000),
      { reloadDone: "resolve" },
    ],
  },
  "a navigation, a reload in progress, a closed window": {
    policy: PACKAGED,
    steps: [
      hide,
      { advance: 30 * MINUTE },
      { emit: "did-navigate" },
      ok("request-1", 2000),
      { advance: 30 * MINUTE },
      ok("request-2", 2000),
      { advance: 5 * MINUTE },
      { advance: 30 * MINUTE },
      { reloadDone: "resolve" },
      { advance: 5 * MINUTE },
      { set: { destroyed: true } },
      { advance: 10 * MINUTE },
      ok("request-3", 2000),
      { set: { destroyed: false } },
      { advance: 5 * MINUTE },
      { emit: "closed" },
      ok("request-4", 2000),
      { advance: 30 * MINUTE },
    ],
  },
  "a short development policy with timers at the same time": {
    policy: FAST,
    steps: [
      hide,
      { advance: 4_000 },
      { advance: 1_000 },
      { advance: 1_000 },
      { advance: 1_500 },
      ok("request-1", 100),
      { advance: 7_000 },
      { advance: 3_000 },
      ok("request-2", 600),
      { advance: 2_000 },
      { advance: 20_000 },
      ok("request-6", 3000),
      { reloadDone: "resolve" },
      { advance: 4_000 },
      ok("request-5", 3000),
      { advance: 3_000 },
      { reloadDone: "resolve" },
      { advance: 3_000 },
    ],
  },
  "an odd development policy": {
    policy: ODD,
    steps: [
      hide,
      { advance: 13_000 },
      ok("request-1", 300.4),
      { advance: 8_000 },
      ok("request-2", 300.5),
      { advance: 5_000 },
      { reloadDone: "reject" },
      { advance: 40_000 },
    ],
  },
};

async function flush(): Promise<void> {
  for (let turn = 0; turn < 10; turn += 1) await Promise.resolve();
}

async function runScenario(start: HiddenReloadPolicy, steps: readonly Step[]) {
  hoisted.ids = 0;
  hoisted.effects = [];
  hoisted.deliver = true;
  vi.useFakeTimers({ now: 0, toFake: ["setTimeout", "clearTimeout", "setInterval", "clearInterval", "Date"] });
  const fakeInterval = globalThis.setInterval;
  const fakeTimeout = globalThis.setTimeout;
  let timeouts = 0;
  globalThis.setInterval = ((callback: () => void, ms: number) =>
    fakeInterval(() => {
      hoisted.effects.push({ timer: "check", at: Date.now() });
      callback();
    }, ms)) as typeof setInterval;
  globalThis.setTimeout = ((callback: () => void, ms: number) => {
    const index = ++timeouts;
    return fakeTimeout(() => {
      hoisted.effects.push({ timer: "answer-timeout", index, at: Date.now() });
      callback();
    }, ms);
  }) as typeof setTimeout;

  const world: World = {
    visible: true,
    minimized: false,
    destroyed: false,
    contentsDestroyed: false,
    loading: false,
    crashed: false,
    audible: false,
    devtools: false,
    canReload: true,
    appBlockers: [],
    policy: start,
  };
  const listeners = new Map<string, (() => void)[]>();
  const listen = (name: string, listener: () => void) => listeners.set(name, [...(listeners.get(name) ?? []), listener]);
  const window = {
    isVisible: () => world.visible,
    isMinimized: () => world.minimized,
    isDestroyed: () => world.destroyed,
    on: listen,
    once: listen,
    webContents: {
      isDestroyed: () => world.contentsDestroyed,
      isLoading: () => world.loading,
      isCrashed: () => world.crashed,
      isCurrentlyAudible: () => world.audible,
      isDevToolsOpened: () => world.devtools,
      on: listen,
    },
  };
  let pending: { resolve: () => void; reject: (error: Error) => void } | null = null;
  const watch = followHiddenReload(window as never, start.checkMs, {
    policy: () => world.policy,
    canReload: () => world.canReload,
    appBlockers: () => [...world.appBlockers],
    reload: () => {
      hoisted.effects.push({ reload: true });
      return new Promise<void>((resolve, reject) => {
        pending = { resolve, reject };
      });
    },
  });
  globalThis.setInterval = fakeInterval;
  globalThis.setTimeout = ((callback: () => void, ms: number) => {
    const index = ++timeouts;
    return fakeTimeout(() => {
      hoisted.effects.push({ timer: "answer-timeout", index, at: Date.now() });
      callback();
    }, ms);
  }) as typeof setTimeout;

  const recorded: unknown[] = [];
  for (const step of steps) {
    hoisted.effects = [];
    if ("advance" in step) {
      await vi.advanceTimersByTimeAsync(step.advance);
    } else if ("set" in step) {
      const { deliver, ...rest } = step.set;
      if (deliver !== undefined) hoisted.deliver = deliver;
      Object.assign(world, rest);
    } else if ("emit" in step) {
      const handlers = listeners.get(step.emit) ?? [];
      if (step.emit === "closed") listeners.delete("closed");
      for (const handler of handlers) handler();
    } else if ("answer" in step) {
      watch.answer(step.answer as never);
    } else {
      const settle = pending;
      pending = null;
      if (settle) {
        if (step.reloadDone === "resolve") settle.resolve();
        else settle.reject(new Error("The page did not load."));
        await flush();
      }
      recorded.push({ ...step, pending: settle !== null, now: Date.now(), effects: hoisted.effects });
      continue;
    }
    recorded.push({ ...step, now: Date.now(), effects: hoisted.effects });
  }
  globalThis.setTimeout = fakeTimeout;
  vi.useRealTimers();
  return recorded;
}

/** `readHiddenReloadPolicy` with each environment, packaged or not. */
function policies() {
  const values = [
    "",
    " ",
    "0",
    "-5",
    "abc",
    "7",
    " 7 ",
    "\t9\n",
    " 9",
    "﻿9",
    "1e1",
    "1E-3",
    "0x10",
    "0X1f",
    "0o17",
    "0b101",
    "-0x10",
    "Infinity",
    "-Infinity",
    "+Infinity",
    "infinity",
    "NaN",
    "1_0",
    "+3",
    ".5",
    "5.",
    ".",
    "+.5e1",
    "0.0001",
    "١٢",
    "9px",
    "1e400",
    "4e-324",
    "00012",
    "2.5e+2",
    "0x",
    "e5",
    "--1",
  ];
  const cases: { env: Record<string, string>; packaged: boolean }[] = [
    { env: {}, packaged: true },
    { env: {}, packaged: false },
    { env: { CODEBOT_HIDDEN_RELOAD: "0" }, packaged: true },
    { env: { CODEBOT_HIDDEN_RELOAD: "0" }, packaged: false },
    { env: { CODEBOT_HIDDEN_RELOAD: "0 " }, packaged: true },
    { env: { CODEBOT_HIDDEN_RELOAD: "1" }, packaged: false },
    { env: { CODEBOT_HIDDEN_RELOAD: "00" }, packaged: false },
    { env: { CODEBOT_DEV_HIDDEN_RELOAD_SECONDS: "5" }, packaged: true },
    {
      env: {
        CODEBOT_DEV_HIDDEN_RELOAD_SECONDS: "2",
        CODEBOT_DEV_HIDDEN_RELOAD_LIMIT_MB: "10",
        CODEBOT_DEV_HIDDEN_RELOAD_GAP_SECONDS: "3",
      },
      packaged: false,
    },
    { env: { CODEBOT_DEV_HIDDEN_RELOAD_SECONDS: "2", CODEBOT_HIDDEN_RELOAD: "0" }, packaged: false },
    { env: { CODEBOT_DEV_HIDDEN_RELOAD_SECONDS: "2000" }, packaged: false },
    { env: { CODEBOT_DEV_HIDDEN_RELOAD_SECONDS: "0.001" }, packaged: false },
    { env: { CODEBOT_DEV_HIDDEN_RELOAD_SECONDS: "1e400", CODEBOT_DEV_HIDDEN_RELOAD_GAP_SECONDS: "1e300" }, packaged: false },
  ];
  for (const name of [
    "CODEBOT_DEV_HIDDEN_RELOAD_SECONDS",
    "CODEBOT_DEV_HIDDEN_RELOAD_LIMIT_MB",
    "CODEBOT_DEV_HIDDEN_RELOAD_GAP_SECONDS",
  ])
    for (const value of values) cases.push({ env: { [name]: value }, packaged: false });
  return cases.map(({ env, packaged }) => ({ env, packaged, policy: readHiddenReloadPolicy(env, packaged) }));
}

/** `hidden-reload:answer` through `ipcMain`: the main window check, the input check, the reply the watch gets. */
async function answers() {
  hoisted.handlers.clear();
  const replies: unknown[] = [];
  const main = { id: 1 };
  const { hiddenReload } = hiddenReloadIpcHandlers({
    isMainWindow: (sender) => sender === (main as never),
    answer: (reply) => {
      replies.push(reply);
    },
  });
  hiddenReload.answer(IPC_ENDPOINTS.hiddenReload.answer.channel);
  const listener = hoisted.handlers.get("hidden-reload:answer");
  if (!listener) throw new Error("no handler");
  const valid = { requestId: "request-1", blockers: ["draft"], memoryMb: 12.5 };
  const payloads: unknown[] = [
    valid,
    { requestId: "r", blockers: [], memoryMb: 0 },
    { requestId: "r", blockers: [], memoryMb: 0, extra: true },
    { requestId: "x".repeat(128), blockers: [], memoryMb: 1 },
    { requestId: "x".repeat(129), blockers: [], memoryMb: 1 },
    { requestId: "😀".repeat(64), blockers: [], memoryMb: 1 },
    { requestId: "😀".repeat(65), blockers: [], memoryMb: 1 },
    { requestId: "", blockers: [], memoryMb: 1 },
    { requestId: 5, blockers: [], memoryMb: 1 },
    { requestId: "r", blockers: ["draft", "draft"], memoryMb: 1 },
    {
      requestId: "r",
      blockers: [
        "workspace",
        "page",
        "dialog",
        "input",
        "draft",
        "edit",
        "upload",
        "sending",
        "working",
        "voice",
        "scroll",
        "side-panel",
        "remote-desktop",
        "dock",
        "island",
      ],
      memoryMb: 1,
    },
    {
      requestId: "r",
      blockers: [
        "workspace",
        "page",
        "dialog",
        "input",
        "draft",
        "edit",
        "upload",
        "sending",
        "working",
        "voice",
        "scroll",
        "side-panel",
        "remote-desktop",
        "dock",
        "island",
        "page",
      ],
      memoryMb: 1,
    },
    { requestId: "r", blockers: ["agents-working"], memoryMb: 1 },
    { requestId: "r", blockers: "draft", memoryMb: 1 },
    { requestId: "r", memoryMb: 1 },
    { requestId: "r", blockers: [], memoryMb: -1 },
    { requestId: "r", blockers: [], memoryMb: -0 },
    { requestId: "r", blockers: [], memoryMb: "5" },
    { requestId: "r", blockers: [], memoryMb: null },
    { requestId: "r", blockers: [], memoryMb: 1e308 },
    [valid],
    null,
    "request-1",
    undefined,
  ];
  const cases: unknown[] = [];
  for (const [mainWindow, payload] of [
    ...payloads.map((payload) => [true, payload] as const),
    [false, valid] as const,
    [false, null] as const,
  ]) {
    replies.length = 0;
    const event = { sender: mainWindow ? main : { id: 2 }, senderFrame: { url: "codebot-app://app/index.html" } };
    let result: unknown;
    try {
      result = { answer: (await listener(event, payload)) ?? null };
    } catch (error) {
      result = { error: { name: (error as Error).name, message: (error as Error).message } };
    }
    cases.push({ mainWindow, payload: payload === undefined ? "<undefined>" : payload, ...(result as object), replies: [...replies] });
  }
  return cases;
}

test("record the hidden reload", async () => {
  delete process.env.ELECTRON_RENDERER_URL;
  const scenarios: unknown[] = [];
  for (const [name, { policy, steps }] of Object.entries(SCENARIOS))
    scenarios.push({ name, policy, steps: await runScenario(policy, steps) });
  const fixture = {
    note: "Recorded by crates/workspace-app/tools/record-hidden-reload.test.ts from the Electron code; times in ms.",
    packaged: PACKAGED,
    policies: policies(),
    answers: await answers(),
    scenarios,
  };
  writeFileSync(out, `${JSON.stringify(fixture, null, 1)}\n`);
});
