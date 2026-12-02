import { readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { resolve } from "node:path";
import { runInNewContext } from "node:vm";
import {
  groupApiMethodName,
  IPC_ENDPOINTS,
  IPC_GROUP_PATHS,
  type IpcEndpoint,
  type IpcGroupName,
} from "@codebot/contracts/ipc";
import { LIVE_PAGE_SEED_CHANNEL } from "@codebot/contracts/live-page-bridge";
import { createCodeBotLogger } from "@codebot/logging";

const HAND_WRITTEN_METHODS: ReadonlyMap<string, IpcEndpoint | null> = new Map<string, IpcEndpoint | null>([
  ["agent.onAttachmentImport", null],
  ["agent.retryAttachmentImport", null],
  ["agent.discardAttachmentImport", null],
  ["agent.addDroppedAgentFolder", null],
  ["agent.onEvent", IPC_ENDPOINTS.agent.scopedEvent],
  ["servers.onPresence", IPC_ENDPOINTS.servers.scopedPresence],
  ["servers.onDirectMessage", IPC_ENDPOINTS.servers.scopedDirectMessage],
  ["servers.onDirectTyping", IPC_ENDPOINTS.servers.scopedDirectTyping],
]);

const SANDBOX_MODULES = new Set(["electron", "events", "timers", "url"]);
const nodeRequire = createRequire(import.meta.url);

const PRELOAD_DIRECTORY = resolve(import.meta.dirname, "../out/preload");

type BridgeMethod = (payloadOrListener: unknown) => unknown;

interface IpcCall {
  readonly method: "invoke" | "on" | "once" | "send" | "sendSync";
  readonly channel: string;
}

interface ExpectedMethod {
  readonly channel: string;
  readonly kind: IpcEndpoint["kind"];
}

interface PreloadEnvironment {
  readonly mainFrame: boolean;
  readonly syncReply: unknown;
}

const PLAIN_ENVIRONMENT: PreloadEnvironment = { mainFrame: true, syncReply: null };

interface PreloadRun {
  readonly worlds: ReadonlyMap<string, unknown>;
  readonly calls: IpcCall[];
  readonly mainWorldScripts: unknown[];
}

const logger = createCodeBotLogger("verify-preload-bundle");
const failures: string[] = [];

const main = runPreload("index.cjs");
const expected = expectedMethods();
for (const [path, endpoint] of HAND_WRITTEN_METHODS) {
  if (endpoint !== null) expected.set(path, { channel: endpoint.channel, kind: endpoint.kind });
}
const exposed = new Map<string, BridgeMethod>();
for (const world of main.worlds.keys()) {
  if (world !== "codebot") failures.push(`index.cjs exposes window.${world}; only window.codebot is allowed.`);
}
if (main.worlds.has("codebot")) collectMethods(main.worlds.get("codebot"), "", exposed);
else failures.push("index.cjs does not expose window.codebot.");
for (const path of exposed.keys()) {
  if (!expected.has(path) && !HAND_WRITTEN_METHODS.has(path)) {
    failures.push(`window.codebot.${path} is exposed, but no endpoint names it.`);
  }
}
for (const path of [...expected.keys(), ...HAND_WRITTEN_METHODS.keys()]) {
  if (!exposed.has(path)) failures.push(`window.codebot.${path} is not exposed.`);
}
for (const [path, endpoint] of expected) {
  const method = exposed.get(path);
  if (method !== undefined) checkCall(main, path, method, endpoint);
}

const teamWebrtc = runPreload("teamWebrtc.cjs");
if (teamWebrtc.worlds.size > 0) {
  failures.push(`teamWebrtc.cjs must expose no world; it exposes: ${[...teamWebrtc.worlds.keys()].join(", ")}.`);
}

const browserPage = runPreload("browserPage.cjs");
if (browserPage.worlds.size > 0) {
  failures.push(`browserPage.cjs must expose no world; it exposes: ${[...browserPage.worlds.keys()].join(", ")}.`);
}
if (browserPage.calls.length > 0) {
  const used = browserPage.calls.map((c) => `${c.method} ${c.channel}`).join(", ");
  failures.push(`browserPage.cjs must use no IPC; it used: ${used}.`);
}
const [pageScript, ...otherPageScripts] = browserPage.mainWorldScripts;
if (
  otherPageScripts.length > 0 ||
  !isPlainObject(pageScript) ||
  !("func" in pageScript) ||
  typeof pageScript.func !== "function"
) {
  failures.push("browserPage.cjs must run exactly one function in the page world.");
}

verifyLivePage();

if (failures.length > 0) {
  logger.error(["The built preload does not match the IPC contract:", ...failures.map((f) => `  ${f}`)].join("\n"));
  process.exit(1);
}
logger.info(`The built preload exposes ${exposed.size} methods, and each one matches its endpoint.`);

function verifyLivePage(): void {
  const app = { kind: "app", storage: "{}", local: "{}", restore: null };
  const runs = [
    { name: "app page", environment: { mainFrame: true, syncReply: app }, scripts: 2, channels: ["sendSync"] },
    {
      name: "document",
      environment: { mainFrame: true, syncReply: { kind: "doc" } },
      scripts: 1,
      channels: ["sendSync"],
    },
    { name: "refused frame", environment: PLAIN_ENVIRONMENT, scripts: 0, channels: ["sendSync"] },
    { name: "subframe", environment: { mainFrame: false, syncReply: app }, scripts: 0, channels: [] },
  ];
  for (const { name, environment, scripts, channels } of runs) {
    const run = runPreload("livePage.cjs", environment);
    if (run.worlds.size > 0) failures.push(`livePage.cjs must expose no world (${name}).`);
    if (run.mainWorldScripts.length !== scripts)
      failures.push(`livePage.cjs ran ${run.mainWorldScripts.length} page functions for the ${name}, not ${scripts}.`);
    const used = run.calls.map((call) => `${call.method} ${call.channel}`);
    const expectedCalls = channels.map((method) => `${method} ${LIVE_PAGE_SEED_CHANNEL}`);
    if (used.join() !== expectedCalls.join())
      failures.push(`livePage.cjs used other IPC for the ${name}: ${used.join(", ")}.`);
  }
}

function runPreload(fileName: string, environment: PreloadEnvironment = PLAIN_ENVIRONMENT): PreloadRun {
  const source = readFileSync(resolve(PRELOAD_DIRECTORY, fileName), "utf8");
  if (/\bimport\s*\(/.test(source)) failures.push(`${fileName} calls import().`);
  for (const [, specifier] of source.matchAll(/\brequire\(([^)]*)\)/g)) {
    const name = /^["']([^"']+)["']$/.exec(specifier ?? "")?.[1];
    if (name === undefined || !SANDBOX_MODULES.has(name)) {
      failures.push(`${fileName} calls require(${specifier}), which a sandboxed preload cannot load.`);
    }
  }

  const worlds = new Map<string, unknown>();
  const calls: IpcCall[] = [];
  const mainWorldScripts: unknown[] = [];
  const pending = () => new Promise<never>(() => undefined);
  const electron = {
    contextBridge: {
      exposeInMainWorld: (name: string, api: unknown) => worlds.set(name, api),
      executeInMainWorld: (script: unknown) => mainWorldScripts.push(script),
    },
    ipcRenderer: {
      invoke: (channel: string) => {
        calls.push({ method: "invoke", channel });
        return pending();
      },
      on: (channel: string) => calls.push({ method: "on", channel }),
      once: (channel: string) => calls.push({ method: "once", channel }),
      removeListener: () => undefined,
      send: (channel: string) => calls.push({ method: "send", channel }),
      sendSync: (channel: string) => {
        calls.push({ method: "sendSync", channel });
        return environment.syncReply;
      },
    },
    webUtils: { getPathForFile: () => "" },
  };
  const window = { addEventListener: () => undefined, postMessage: () => undefined, location: { search: "" } };
  const module = { exports: {} };
  const context = {
    require: (name: string) => {
      if (name === "electron") return electron;
      if (SANDBOX_MODULES.has(name)) return nodeRequire(`node:${name}`);
      throw new Error(`The verifier has no fake for ${name}.`);
    },
    module,
    exports: module.exports,
    window,
    process: { isMainFrame: environment.mainFrame },
    console,
    URL,
    URLSearchParams,
    crypto,
    structuredClone,
  };
  try {
    runInNewContext(source, context, { filename: fileName });
  } catch (error) {
    failures.push(`${fileName} failed to load: ${error instanceof Error ? error.message : String(error)}`);
  }
  return { worlds, calls, mainWorldScripts };
}

function expectedMethods(): Map<string, ExpectedMethod> {
  const methods = new Map<string, ExpectedMethod>();
  for (const [group, endpoints] of Object.entries(IPC_ENDPOINTS)) {
    const parent = isGroupName(group) ? IPC_GROUP_PATHS[group] : null;
    if (parent === null) continue;
    for (const [key, endpoint] of Object.entries(endpoints)) {
      const name = groupApiMethodName(key, endpoint);
      methods.set(parent === "" ? name : `${parent}.${name}`, { channel: endpoint.channel, kind: endpoint.kind });
    }
  }
  return methods;
}

function collectMethods(value: unknown, path: string, into: Map<string, BridgeMethod>): void {
  if (isBridgeMethod(value)) {
    into.set(path, value);
    return;
  }
  if (!isPlainObject(value)) {
    failures.push(`window.codebot${path ? `.${path}` : ""} is not a function or a method group.`);
    return;
  }
  for (const [key, child] of Object.entries(value)) collectMethods(child, path ? `${path}.${key}` : key, into);
}

function checkCall(run: PreloadRun, path: string, method: BridgeMethod, expected: ExpectedMethod) {
  const start = run.calls.length;
  try {
    method(() => undefined);
  } catch (error) {
    failures.push(`window.codebot.${path} threw: ${error instanceof Error ? error.message : String(error)}.`);
    return;
  }
  const sent = run.calls.slice(start);
  const operation = expected.kind === "request" ? "ipcRenderer.invoke" : "ipcRenderer.on or ipcRenderer.once";
  const call = sent.length === 1 ? sent[0] : undefined;
  const operationMatches = expected.kind === "request" ? call?.method === "invoke" : call?.method !== "invoke";
  if (call?.channel !== expected.channel || !operationMatches) {
    const used = sent.map((c) => `${c.method} ${c.channel}`).join(", ") || "no channel";
    failures.push(`window.codebot.${path} must call ${operation} on ${expected.channel}; it used: ${used}.`);
  }
}

function isPlainObject(value: unknown): value is object {
  if (typeof value !== "object" || value === null) return false;
  const prototype = Object.getPrototypeOf(value);
  return prototype !== null && Object.getPrototypeOf(prototype) === null;
}

function isGroupName(name: string): name is IpcGroupName {
  return Object.hasOwn(IPC_ENDPOINTS, name);
}

function isBridgeMethod(value: unknown): value is BridgeMethod {
  return typeof value === "function";
}
