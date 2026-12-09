// biome-ignore-all lint: fixture recorder script, run by hand with bun; it feeds loose JSON to the code under test.
// Records tests/fixtures/attention-registry.json from the REAL AttentionRegistry, driven through all of it: the
// prompts (dynamic-tool questions, Codex user input, MCP elicitation, UI blocks with the API-key, location and Vault
// forms, auto answers), the detach / expire / release timers, the browser takeovers (request_takeover, submit_secret,
// the shared password manager fill), the Vault tools, the card fill approval, a few approvals, and every query, with
// logging fakes for each dependency.
//
// Faked in this process only: `Date` and `setTimeout` (a fake clock; an "advance" operation fires the due timers in
// due order), `randomUUID` (h1, h2, ... in call order), `redactText` / `registerSecretValue` of the logging package,
// `normalizeTwoStepKey` / `twoStepKeySecret`, `parseBrowserToolCall` and `repairBrowserToolInput` (so that the port
// calls are logged; the Rust registry takes them as ports).
// Run from the repo root:  bun crates/runtime/tools/record-attention-registry.ts
import { mock } from "bun:test";
import * as realCrypto from "node:crypto";
import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import * as realTwoStep from "@codebot/contracts/two-step-code";
import * as realLogging from "@codebot/logging";

const here = dirname(fileURLToPath(import.meta.url));
const root = join(here, "..", "..", "..");
const out = join(here, "..", "tests", "fixtures");
mkdirSync(out, { recursive: true });

const clone = <T>(v: T): T => JSON.parse(JSON.stringify(v ?? null));
let log: any[] = [];
const record = (entry: any) => log.push(clone(entry));

// ---- module fakes ----
let uuids = 0;
mock.module("node:crypto", () => ({ ...realCrypto, randomUUID: () => `h${++uuids}` }));
const quietLogger: any = new Proxy({}, { get: (_target, name) => (name === "child" ? () => quietLogger : () => undefined) });
mock.module("@codebot/logging", () => ({
  ...realLogging,
  // The log lines are not ported; a quiet logger keeps its own redactText calls out of the port log.
  createCodeBotLogger: () => quietLogger,
  redactText: (text: string) => {
    const ret = text.replace(/SECRET\w*/g, "[redacted]");
    record({ k: "redactText", text, ret });
    return ret;
  },
  registerSecretValue: (value: string) => record({ k: "registerSecretValue", value }),
}));
mock.module("@codebot/contracts/two-step-code", () => ({
  ...realTwoStep,
  normalizeTwoStepKey: (text: string) => {
    const ret = text.startsWith("JBSW") ? text.toUpperCase() : null;
    record({ k: "normalizeTwoStepKey", text, ret });
    return ret;
  },
  twoStepKeySecret: (text: string) => {
    const ret = text.startsWith("JBSW") ? `sec-${text}` : null;
    record({ k: "twoStepKeySecret", text, ret });
    return ret;
  },
}));
const world: any = {};
const realTools = await import(join(root, "src/backend/browser-tools.ts"));
mock.module(join(root, "src/backend/browser-tools.ts"), () => ({
  ...realTools,
  parseBrowserToolCall: (tool: string, value: unknown) => {
    if (world.parse === "throw") {
      record({ k: "parseBrowserToolCall", tool, args: value, ret: { throw: "Invalid arguments." } });
      throw new Error("Invalid arguments.");
    }
    const ret = { tool: world.parse === "other" ? "other_tool" : tool, args: clone(value) };
    record({ k: "parseBrowserToolCall", tool, args: value, ret: { ok: ret } });
    return ret;
  },
}));
const realInput = await import(join(root, "src/backend/browser-tool-input.ts"));
mock.module(join(root, "src/backend/browser-tool-input.ts"), () => ({
  ...realInput,
  repairBrowserToolInput: (tool: string, value: unknown) => {
    record({ k: "repairBrowserToolInput", tool, args: value, ret: value });
    return { value };
  },
}));

// ---- fake clock ----
const START = 1_765_000_000_000;
let now = START;
const RealDate = Date;
class FakeDate extends RealDate {
  constructor(...args: any[]) {
    if (args.length === 0) super(now);
    else super(...(args as [any]));
  }
  static now() {
    return now;
  }
}
(globalThis as any).Date = FakeDate;
let seq = 0;
let timers: { seq: number; due: number; fn: () => void; cleared: boolean }[] = [];
(globalThis as any).setTimeout = (fn: () => void, ms?: number) => {
  const delay = typeof ms === "number" && ms >= 1 && ms <= 2147483647 ? ms : 1;
  const timer = { seq: ++seq, due: now + delay, fn, cleared: false, unref() { return timer; } };
  timers.push(timer);
  return timer;
};
(globalThis as any).clearTimeout = (timer: any) => {
  if (timer && typeof timer === "object" && "seq" in timer) timer.cleared = true;
};
const flush = async () => {
  for (let i = 0; i < 8; i++) await new Promise((resolve) => setImmediate(resolve));
};

const { Effect, Exit, Fiber } = await import("effect");
const { AttentionRegistry } = await import(join(root, "src/backend/agent/attention-registry.ts"));
const { BrowserOperationError } = await import(join(root, "src/backend/browser-effects.ts"));
const prompts = await import(join(root, "src/backend/agent/prompts.ts"));
const ui = await import(join(root, "packages/contracts/src/ui-blocks.ts"));

function rng(seed: number) {
  let a = seed >>> 0;
  return () => {
    a = (a + 0x6d2b79f5) >>> 0;
    let t = a;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

const THREADS: Record<string, string> = { t1: "a1", t2: "a2", t3: "a1" };
const IDS: (string | number)[] = [1, 2, "r3", "4", 5, "r6"];
const SECURE_FAILURES = ["Authentication page changed.", "Authentication field did not keep the value."];
const TABS = [
  { id: "tab-1", ownerAgentId: "a1", ownerThreadId: "pub-t1", url: "https://example.com/login", title: "Sign in" },
  { id: "tab-2", ownerAgentId: "a2", ownerThreadId: "pub-t2", url: "http://local.test/", title: "Router" },
  { id: "tab-3", ownerAgentId: null, ownerThreadId: "pub-t3", url: "https://shop.test/", title: "Shop" },
];
const LOGINS = [
  { id: "codebot:l1", username: "ada", hasOneTimePassword: true, title: "Example" },
  { id: "op:l2", username: "bob", hasOneTimePassword: false, title: "Example (op)" },
];
const SPECS: Record<string, any> = {
  confirm: ui.normalizeUiBlockSpec({ type: "confirm", title: "Deploy now?", actions: [{ id: "go", label: "Deploy", style: "primary" }, { id: "stop", label: "Cancel" }], fields: [{ label: "Env", value: "prod" }], preview: "Dear team,\nhello" }),
  danger: ui.normalizeUiBlockSpec({ type: "confirm", title: "Delete it?", danger: true, actions: [{ id: "go", label: "Delete", style: "primary" }, { id: "stop", label: "Keep" }] }),
  choice: ui.normalizeUiBlockSpec({ type: "choice", title: "Pick one", options: [{ id: "a", label: "Option A" }, { id: "b", label: "Option B" }], multiple: true }),
  quick: ui.normalizeUiBlockSpec({ type: "quick_replies", title: "Quick", options: [{ id: "y", label: "Yes" }, { id: "n", label: "No" }], allowText: true }),
  form: ui.normalizeUiBlockSpec({ type: "form", title: "Fill in", fields: [{ id: "name", kind: "text", label: "Name", required: true }, { id: "pin", kind: "text", label: "PIN", secret: true }] }),
};
const TEXTS: Record<string, string[]> = {
  key: ["sk-SECRET-123", "sk-SECRET-123", "sk-SECRET-123", "", "  "],
  location: [JSON.stringify({ latitude: 52.52, longitude: 13.4, accuracyMeters: 20, capturedAt: "2025-12-06T10:00:00.000Z" }), "Berlin", ""],
  website: ["example.com", "example.com", "http://192.168.1.1", ""],
  username: ["ada", ""],
  password: ["hunter2SECRET", "hunter2SECRET", ""],
  number: ["4242 4242 4242 4242", "5555555555554444", "378282246310005", ""],
  expiry: ["04/27", "4 / 2027", "13/99", "", "4/202"],
  securityCode: ["123", ""],
  fullName: ["Ada Lovelace", ""],
  email: ["ada@example.com", ""],
  name: ["Ada", "", "SECRET name"],
  pin: ["1234"],
};

const scenarios: any[] = [];
// Seeds past 220 have a focus: the weights and the fakes favour one flow, so that its rare branches are covered.
const FOCUS: Record<string, Record<string, number>> = {
  takeover: { takeover: 14, secretAnswer: 12, takeoverAnswer: 6, advance: 4, cancel: 3, closeDetached: 3, expireDetached: 3, clearTurn: 2, interrupt: 2 },
  apikey: { uiblock: 10, answer: 14, local: 4, advance: 2 },
  vault: { uiblock: 8, answer: 12, requestVault: 6, saveVault: 6, deleteVault: 3, listVault: 2, listLogins: 3, cardFill: 4, respondApproval: 4 },
  late: { uiblock: 8, dynamic: 6, answer: 10, advance: 8, cancel: 4, detachOf: 3, closeDetached: 4, expireDetached: 3, release: 3 },
};
for (let seed = 1; seed <= 380; seed++) {
  const r = rng(seed * 7919);
  const pick = <T>(l: readonly T[]): T => l[Math.floor(r() * l.length)] as T;
  const chance = (p: number) => r() < p;
  now = START;
  timers = [];
  uuids = 0;
  const options = {
    hasApiKeys: chance(0.8),
    hasVaultItems: chance(0.8),
    hasPasswordVault: chance(0.75),
    canPrepareSecret: chance(0.85),
    hasSignInCheck: chance(0.6),
    userAnswerLimitMs: pick([null, 30_000]),
    seedWelcome: chance(0.5),
    focus: seed > 220 ? pick(Object.keys(FOCUS)) : null,
  };
  const snapshots = new Map<string, any>();
  const clientInfo: Record<string, { userInputNote: boolean; provider: string }> = {
    c1: { userInputNote: chance(0.5), provider: "codex" },
    c2: { userInputNote: chance(0.5), provider: "claude" },
  };
  const fail = (message: string, plain = true, extra: any = {}) => ({ fail: { message, plain, ...extra } });
  const portFailure = (ret: any) => {
    const cause = ret.fail.plain ? new Error(ret.fail.message) : Object.assign(new Error(ret.fail.message), { code: "EVAULT" });
    return { cause, ...(ret.fail.sources ? { sources: ret.fail.sources } : {}), ...(ret.fail.logins ? { logins: ret.fail.logins } : {}) };
  };
  const effectOf = (ret: any) => ("fail" in ret ? Effect.fail(portFailure(ret)) : Effect.succeed(ret.ok));
  const clients: Record<string, any> = {};
  const clientOf = (name: string) =>
    (clients[name] ??= {
      respond: (requestId: any, reply: any) => {
        record({ k: "respond", client: name, requestId, reply, ret: world.throwRespond ? "throw" : "ok" });
        if (world.throwRespond) throw new Error("respond failed");
      },
      get running() {
        record({ k: "running", client: name, ret: world.running });
        return world.running;
      },
      get userInputNote() {
        const ret = clientInfo[name]!.userInputNote;
        record({ k: "userInputNote", client: name, ret });
        return ret;
      },
      get provider() {
        const ret = clientInfo[name]!.provider;
        record({ k: "provider", client: name, ret });
        return ret;
      },
    });
  let secrets = 0;
  const browser: any = {
    listTabs: () => {
      const ret = TABS.filter((tab) => world.tabs.includes(tab.id));
      record({ k: "listTabs", ret });
      return clone(ret);
    },
    toolCanUseTab: (params: any, tabId: string) => {
      record({ k: "toolCanUseTab", params, tabId, ret: world.canUseTab });
      return world.canUseTab;
    },
    beginTakeover: (tabId: string) => {
      const ret = world.beginFails ? { fail: "The tab closed." } : "ok";
      record({ k: "beginTakeover", tabId, ret });
      return ret === "ok" ? Effect.void : Effect.fail(new BrowserOperationError({ cause: new Error("The tab closed.") }));
    },
    endTakeover: (tabId: string, completed: boolean) => record({ k: "endTakeover", tabId, completed }),
  };
  if (options.hasSignInCheck)
    browser.takeoverSignInArrived = (tabId: string) => {
      record({ k: "takeoverSignInArrived", tabId, ret: world.signIn });
      return world.signIn;
    };
  if (options.canPrepareSecret)
    browser.prepareSecret = (params: any) => {
      if (world.prepare !== "ok") {
        const errorCause = world.prepare === "error";
        record({ k: "prepareSecret", params, ret: { fail: errorCause ? "Secure input is not ready." : null } });
        return Effect.fail(new BrowserOperationError({ cause: errorCause ? new Error("Secure input is not ready.") : "raw" }));
      }
      const handle = `s${++secrets}`;
      const shown = {
        handle,
        request: { method: pick(["password", "password", "authenticator", "otp"]), origin: pick(["https://example.com", "https://example.com", "http://local.test"]), digits: 6 },
        agentScriptedOrigin: pick([false, false, false, true]),
        vaultFillable: pick([true, true, true, false]),
        withCode: chance(0.2),
      };
      record({ k: "prepareSecret", params, ret: shown });
      return Effect.succeed({
        ...clone(shown),
        cancel: () => record({ k: "secretCancel", secret: handle }),
        submit: (secret: string, vault: boolean, code?: string) => {
          const mode = world.submit;
          const ret = mode === "fail" ? { fail: world.submitReason } : mode;
          record({ k: "secretSubmit", secret: handle, value: secret, vault, code: code ?? null, ret });
          if (mode !== "fail") return Effect.succeed(mode);
          const message = world.submitReason ? `${world.submitReason} (step 2)` : "Something else.";
          return Effect.fail(new BrowserOperationError({ cause: new Error(message) }));
        },
      });
    };
  const vaultItems = options.hasVaultItems
    ? {
        ready: () => (record({ k: "vaultReady", ret: world.vaultReady }), world.vaultReady),
        status: () => (record({ k: "vaultStatus", ret: world.vaultStatus }), world.vaultStatus),
        saveApiKey: (apiKey: any, agent: any, only: boolean) => {
          const ret = world.vaultFail ? fail("Vault write failed.", world.plainFail) : { ok: { id: "v-key", kind: "apiKey", name: apiKey.name, created: world.created } };
          record({ k: "vaultSaveApiKey", apiKey, agent, only, ret });
          return effectOf(ret);
        },
        addEntered: (item: any, agent: any) => {
          const ret = world.vaultFail ? fail("Vault write failed.", world.plainFail) : { ok: { id: "v-new", kind: item.kind, name: pick(["Example", ""]) } };
          record({ k: "vaultAddEntered", item, agent, ret });
          return effectOf(ret);
        },
        listForAgent: (agentId: string) => {
          if (world.listThrows) {
            record({ k: "vaultListForAgent", agentId, ret: { throw: "Vault read failed." } });
            throw new Error("Vault read failed.");
          }
          const ret = { logins: [{ id: "v-1", kind: "login", name: "Example" }], cards: [{ id: "card-1", label: "", last4: "4242" }, { id: "card-2", label: "Work Visa", last4: "1111" }], contacts: [] };
          record({ k: "vaultListForAgent", agentId, ret: { ok: ret } });
          return clone(ret);
        },
        save: (change: any, agent: any) => {
          const ret = world.vaultFail ? fail("Vault write failed.", world.plainFail) : { ok: { id: change.id ?? "v-saved", kind: change.kind === "newLogin" ? "login" : change.kind, name: "Saved item", ...(world.changed === null ? {} : { changed: world.changed }), created: world.created } };
          record({ k: "vaultSave", change, agent, ret });
          return effectOf(ret);
        },
        saveLogin: (login: any, agent: any) => {
          const ret = world.vaultFail ? fail("Vault write failed.", world.plainFail) : { ok: { id: "v-login", kind: "login", name: "example.com", created: world.created, changed: world.changed ?? true } };
          record({ k: "vaultSaveLogin", login, agent, ret });
          return effectOf(ret);
        },
        delete: (id: string, agentId: string) => {
          const ret = world.vaultFail ? fail("Vault write failed.", world.plainFail) : { ok: id === "v-404" ? null : { id, kind: "login", name: "Old login" } };
          record({ k: "vaultDelete", id, agentId, ret });
          return effectOf(ret);
        },
        approveCardFill: (cardId: string, page: string, frames: string[]) => {
          const ret = world.vaultFail ? fail("Card approval failed.", true) : { ok: null };
          record({ k: "vaultApproveCardFill", cardId, page, frames, ret });
          return "fail" in ret ? Effect.fail(portFailure(ret)) : Effect.void;
        },
      }
    : null;
  const passwordVault = options.hasPasswordVault
    ? {
        connected: () => (record({ k: "passwordVaultConnected", ret: world.pvConnected }), world.pvConnected),
        loginsFor: (origin: string, agentId?: string) => {
          const ret =
            world.logins === "fail"
              ? fail("Manager locked.", true)
              : world.logins === "partial"
                ? fail("Manager partly locked.", true, { sources: ["1Password"], logins: LOGINS.slice(0, 1) })
                : { ok: world.logins === "none" ? null : world.logins === "empty" ? [] : world.logins === "one" ? LOGINS.slice(0, 1) : LOGINS };
          record({ k: "loginsFor", origin, agentId: agentId ?? null, ret });
          return effectOf(ret);
        },
        secretFor: (loginId: string, origin: string, kind: string, agentId?: string) => {
          const ret = world.secretFor === "fail" ? fail("Secret read failed.", true) : { ok: world.secretFor === "none" ? null : kind === "totp" ? (world.code ?? null) : "pw-SECRET" };
          record({ k: "secretFor", loginId, origin, kind, agentId: agentId ?? null, ret });
          return effectOf(ret);
        },
      }
    : null;
  const apiKeys = options.hasApiKeys
    ? {
        save: (agent: any, name: string, value: string) => {
          const ret = world.apiFail ? fail("Key file not writable.") : { ok: { name, path: `/keys/${name}` } };
          record({ k: "apiKeysSave", agent, name, value, ret });
          return effectOf(ret);
        },
        remove: (agentId: string, name: string) => {
          const ret = { ok: null };
          record({ k: "apiKeysRemove", agentId, name, ret });
          return Effect.void;
        },
        list: (agentId: string) => {
          const ret = { ok: world.apiListed ? [{ name: "OPENAI_API_KEY", path: "/vault/OPENAI_API_KEY", source: "vault" }] : [] };
          record({ k: "apiKeysList", agentId, ret });
          return Effect.succeed(clone(ret.ok));
        },
      }
    : null;
  const registry = new AttentionRegistry({
    conversation: {
      agentForThread: (threadId: string) => {
        const ret = THREADS[threadId];
        record({ k: "agentForThread", threadId, ret: ret ?? null });
        return ret;
      },
      publicThreadId: (agentId: string, threadId: string) => {
        const ret = `pub-${threadId}`;
        record({ k: "publicThreadId", agentId, threadId, ret });
        return ret;
      },
      ensureSnapshot: (agentId: string, threadId: string) => {
        record({ k: "ensureSnapshot", agentId, threadId });
        const key = `${agentId}|${threadId}`;
        if (!snapshots.has(key)) {
          const messages: any[] = [];
          if (options.seedWelcome && agentId === "a1" && threadId === "pub-t1")
            messages.push({ id: "welcome-1", turnId: "turn-1", author: "assistant", text: "Hi", itemType: "agent_welcome" });
          snapshots.set(key, { agentId, threadId, messages });
        }
        return snapshots.get(key);
      },
      emitConversation: (snapshot: any, reason?: string, details?: any) => {
        record({ k: "emitConversation", snapshot, reason: reason ?? null, details: details ?? null, ret: world.throwEmit ? "throw" : "ok" });
        if (world.throwEmit) throw new Error("emit failed");
      },
    },
    browser,
    routines: {
      markNeedsAttention: (turnId: string | null) => record({ k: "markNeedsAttention", turnId }),
      markRunningForTurn: (turnId: string | null) => record({ k: "markRunningForTurn", turnId }),
      runsTurn: (turnId: string) => {
        const ret = world.routine.includes(turnId);
        record({ k: "runsTurn", turnId, ret });
        return ret;
      },
    },
    approvalAutomation: {
      autoApproves: (agentId: string) => {
        const ret = world.automated.includes(agentId);
        record({ k: "autoApproves", agentId, ret });
        return ret;
      },
      set: () => Effect.succeed({ defaultAutoApprove: false, autoApproveOverrides: {} }),
    },
    workspaceSandboxed: (agentId: string) => {
      const ret = world.sandboxed.includes(agentId);
      record({ k: "workspaceSandboxed", agentId, ret });
      return ret;
    },
    confinedWritesAllowed: (agentId: string, paths: readonly string[]) => {
      record({ k: "confinedWritesAllowed", agentId, paths, ret: false });
      return false;
    },
    messagingThread: (threadId: string) => {
      const ret = world.messaging.includes(threadId);
      record({ k: "messagingThread", threadId, ret });
      return ret;
    },
    messagingRequestTurn: (agentId: string, turnId: string) => {
      record({ k: "messagingRequestTurn", agentId, turnId, ret: world.requestTurn });
      return world.requestTurn;
    },
    approvalChatThread: (agentId: string, threadId: string) => {
      const ret = `chat-${threadId}`;
      record({ k: "approvalChatThread", agentId, threadId, ret });
      return ret;
    },
    emit: (event: any) => record({ k: "emit", event }),
    emitError: (code: string, error: any, agentId?: string) => record({ k: "emitError", code, error: String(error?.message ?? error), agentId: agentId ?? null }),
    emitRuntimeSnapshot: () => record({ k: "emitRuntimeSnapshot" }),
    passwordVault,
    vaultItems,
    apiKeys,
    agentName: (agentId: string) => {
      const ret = world.names ? `Agent ${agentId}` : undefined;
      record({ k: "agentName", agentId, ret: ret ?? null });
      return ret;
    },
    noteVaultChange: (agentId: string, threadId: string, turnId: string, text: string) => record({ k: "noteVaultChange", agentId, threadId, turnId, text }),
    codexSubagentParent: (childThreadId: string) => {
      const ret = childThreadId === "sub" ? world.parent : undefined;
      record({ k: "codexSubagentParent", childThreadId, ret: ret ?? null });
      return ret ? clone(ret) : undefined;
    },
    lateAnswerTarget: (agentId: string, publicThreadId: string) => {
      record({ k: "lateAnswerTarget", agentId, publicThreadId, ret: world.late });
      return world.late ? clone(world.late) : null;
    },
    sendLateAnswer: (agentId: string, target: any, text: string, sender: any) => record({ k: "sendLateAnswer", agentId, target, text, sender: sender ?? null }),
    ...(options.userAnswerLimitMs === null ? {} : { userAnswerLimitMs: options.userAnswerLimitMs }),
  } as never);

  // ---- bookkeeping ----
  const blocks = new Map<string, any>(); // JSON(requestId) -> the surfaced block
  const fibers = new Map<string, any>(); // call label -> waiting takeover fiber
  const settled: any[] = [];
  let calls = 0;
  const takeoverCalls = new Set<string>();
  const observe = (label: string, fiber: any) => {
    fibers.set(label, fiber);
    fiber.addObserver((exit: any) => {
      fibers.delete(label);
      if (Exit.isSuccess(exit)) settled.push({ call: label, value: clone(exit.value) });
      else if (Exit.hasInterrupts(exit)) settled.push({ call: label, interrupted: true });
      else if (exit.cause.reasons.some((reason: any) => reason._tag === "Die"))
        settled.push({ call: label, defect: String(exit.cause.reasons.find((reason: any) => reason._tag === "Die").defect?.message) });
      else {
        const error = exit.cause.reasons.find((reason: any) => reason._tag === "Fail")?.error;
        settled.push({ call: label, failure: String(error?.cause?.cause?.message ?? error?.cause?.message ?? error?.message ?? exit.cause) });
      }
    });
  };
  const thread = () => pick(["t1", "t1", "t1", "t2", "t2", "t3", "sub", "tx", ""]);
  const turn = () => pick(["turn-1", "turn-1", "turn-1", "turn-2", "turn-2", ""]);
  const providerStops = (request: any) => {
    if (chance(0.25)) request.detachAfterMs = pick([5_000, 120_000]);
    if (chance(0.15)) request.answerBeforeMs = pick([3_000, 90_000]);
    if (chance(0.15)) request.subagent = true;
    return request;
  };
  const questionList = () =>
    Array.from({ length: pick([1, 1, 2]) }, (_, i) => {
      const q: any = { header: pick(["Pick", "Name"]), question: pick(["Which one?", "Your name?"]) };
      if (chance(0.7)) q.id = pick([`q${i + 1}`, `q${i + 1}`, "SECRET_q"]);
      if (chance(0.5)) q.options = [{ label: "Yes", description: "" }, { label: pick(["No", "SECRET opt"]), description: "d" }];
      if (chance(0.15)) q.isSecret = true;
      if (chance(0.1)) q.multiSelect = true;
      return q;
    });
  const answersFor = (questions: any[]) => {
    const answers: Record<string, string[]> = {};
    for (const q of questions) {
      if (!chance(0.9)) continue;
      const options = (q.options ?? []).map((o: any) => o.label);
      if (options.length && chance(0.8)) answers[q.id] = chance(0.15) ? options.slice(0, 2) : [pick(options)];
      else answers[q.id] = [pick(TEXTS[q.id] ?? ["hello", "", "Option A"])];
    }
    if (chance(0.06)) answers.zz = ["x"];
    return answers;
  };
  const surfacedPrompt = (requestId: unknown) =>
    log.some((entry) => entry.k === "emit" && entry.event.type === "prompt" && entry.event.requestId === requestId);
  const pendingIds = () => registry.pendingPrompts().map((p: any) => p.requestId);
  const takeoverIds = () => registry.runtimeAttention().pendingBrowserTakeovers.map((t: any) => t.requestId);
  const toolParams = (tool: string, args: any) => {
    const threadId = pick(["t1", "t1", "t2", "t3"]);
    const params: any = { threadId, turnId: pick(["turn-1", "turn-2"]), callId: "call-v", namespace: "codebot_browser", tool, arguments: args };
    if (chance(0.9)) params.ownerAgentId = THREADS[threadId];
    return params;
  };

  const ops: any[] = [];
  const count = 14 + Math.floor(r() * 22);
  for (let i = 0; i < count; i++) {
    const weights: [string, number][] = [
      ["dynamic", 3], ["uiblock", 5], ["prompt", 2], ["mcp", 2], ["answer", registry.pendingPrompts().length ? 10 : 1],
      ["local", 2], ["granted", 1], ["clearTurn", 1], ["release", 1], ["closeDetached", 1], ["expireDetached", 1],
      ["clearPrompts", 1], ["cancel", 2], ["detachOf", 1], ["advance", 3], ["queries", 2], ["approval", 2],
      ["respondApproval", 2], ["takeover", 6], ["takeoverAnswer", 2], ["secretAnswer", takeoverIds().length ? 6 : 1],
      ["clearTakeovers", 1], ["missingTabs", 1], ["interrupt", 1], ["listVault", 2], ["saveVault", 4],
      ["requestVault", 3], ["deleteVault", 2], ["listLogins", 2], ["cardFill", 2],
    ];
    if (options.focus) for (const entry of weights) entry[1] = FOCUS[options.focus]![entry[0]] ?? Math.min(entry[1], 1);
    let roll = r() * weights.reduce((n, [, w]) => n + w, 0);
    const kind = (weights.find(([, w]) => (roll -= w) < 0) ?? weights[0])[0];
    Object.assign(world, {
      sandboxed: ["a1", "a2"].filter(() => chance(0.2)),
      automated: ["a1", "a2"].filter(() => chance(0.3)),
      running: chance(0.8),
      throwRespond: chance(0.02),
      throwEmit: chance(0.02),
      messaging: chance(0.05) ? ["pub-t2"] : [],
      requestTurn: chance(0.04),
      routine: chance(0.15) ? ["turn-2"] : [],
      late: pick([null, { taskId: "task-1" }, {}, { taskId: "task-1" }]),
      parent: pick([undefined, { agentId: "a1", threadId: "t1", turnId: "turn-1" }, { agentId: "a2", threadId: "t1", turnId: "turn-1" }]),
      names: chance(0.5),
      parse: pick(["ok", "ok", "ok", "ok", "ok", "ok", "ok", "ok", "ok", "ok", "throw", "other"]),
      tabs: pick([["tab-1", "tab-2", "tab-3"], ["tab-1", "tab-2", "tab-3"], ["tab-1", "tab-2", "tab-3"], ["tab-1", "tab-3"], ["tab-2"]]),
      canUseTab: chance(0.93),
      beginFails: chance(0.06),
      signIn: pick([true, false]),
      prepare: pick(["ok", "ok", "ok", "ok", "ok", "error", "raw"]),
      submit: pick(["submitted", "submitted", "takeover", "fail"]),
      submitReason: pick([...SECURE_FAILURES, ""]),
      vaultReady: chance(0.9),
      vaultStatus: pick(["ready", "unavailable", "unreadable", "missing"]),
      vaultFail: chance(0.1),
      plainFail: chance(0.5),
      created: chance(0.6),
      changed: pick([null, true, false]),
      listThrows: chance(0.08),
      pvConnected: chance(0.8),
      logins: pick(["all", "one", "one", "none", "empty", "fail", "partial"]),
      secretFor: pick(["ok", "ok", "ok", "none", "fail"]),
      code: pick(["123456", null, ""]),
      apiFail: chance(0.1),
      apiListed: chance(0.85),
    });
    if (options.focus === "takeover")
      Object.assign(world, {
        pvConnected: chance(0.9),
        prepare: chance(0.9) ? "ok" : world.prepare,
        logins: pick(["one", "one", "all", "partial", "fail", "none"]),
        secretFor: pick(["ok", "ok", "ok", "none"]),
        late: chance(0.7) ? { taskId: "task-1" } : null,
        canUseTab: true,
        tabs: ["tab-1", "tab-2", "tab-3"],
        parse: chance(0.95) ? "ok" : "throw",
        requestTurn: false,
        beginFails: chance(0.03),
        routine: chance(0.2) ? ["turn-1"] : [],
        submit: pick(["submitted", "submitted", "takeover", "fail", "fail"]),
      });
    if (options.focus === "apikey" || options.focus === "vault")
      Object.assign(world, { vaultReady: chance(0.95), apiFail: chance(0.15), vaultFail: chance(0.12), parse: chance(0.95) ? "ok" : "other", requestTurn: false, messaging: [] });
    if (options.focus === "late") Object.assign(world, { late: chance(0.85) ? { taskId: "task-1" } : {}, requestTurn: false, messaging: [] });
    log = [];
    settled.length = 0;
    let input: any = {};
    let res: any = null;
    let failure: any = null;
    let thrown: string | null = null;
    const clientName = pick(["c1", "c2"]);
    const client = clientOf(clientName);
    const runEffect = async (effect: any) => {
      const exit: any = await Effect.runPromiseExit(effect);
      if (Exit.isSuccess(exit)) return clone(exit.value);
      const failed = exit.cause.reasons.find((reason: any) => reason._tag === "Fail")?.error;
      if (failed) failure = { kind: failed.cause?.constructor?.name ?? null, message: String(failed.cause?.message) };
      else thrown = String(exit.cause.reasons.find((reason: any) => reason._tag === "Die")?.defect?.message ?? exit.cause);
      return null;
    };
    try {
      if (kind === "dynamic") {
        const args: any = chance(0.9) ? { questions: chance(0.08) ? [] : questionList() } : "bad";
        const request = providerStops({ id: pick(IDS), method: "item/tool/call", params: { threadId: thread(), turnId: turn(), callId: "call-q", namespace: null, tool: "request_user_input", arguments: args } });
        input = { client: clientName, request };
        registry.surfaceDynamicPrompt(client, request);
        if (surfacedPrompt(request.id)) blocks.delete(JSON.stringify(request.id));
      } else if (kind === "uiblock") {
        const which =
          options.focus === "apikey"
            ? pick(["apiKey", "apiKeyVault", "apiKeyVault", "location"])
            : options.focus === "vault"
              ? pick(["vault", "vault", "location", "confirm"])
              : pick(["confirm", "confirm", "danger", "choice", "quick", "form", "apiKey", "apiKey", "apiKeyVault", "apiKeyVault", "location", "location", "vault", "vault", "vault"]);
        const request = providerStops({ id: pick(IDS), method: "item/tool/call", params: { threadId: thread(), turnId: turn(), callId: "call-b", namespace: null, tool: "show_block", arguments: {} } });
        const block: any = { blockId: pick(["b1", "b1", "b2", "b2", "SECRET_b", "bad id"]) };
        if (which === "apiKey" || which === "apiKeyVault") {
          const vault = which === "apiKeyVault";
          block.spec = prompts.apiKeyFormSpec({ name: "OPENAI_API_KEY", title: "Add your key", vault });
          block.apiKey = vault ? { name: "OPENAI_API_KEY", vault: true } : { name: "OPENAI_API_KEY" };
        } else if (which === "location") {
          block.spec = prompts.locationFormSpec("Where are you?");
          block.location = true;
        } else if (which === "vault") {
          const vaultKind = pick(["login", "card", "contact"]);
          block.spec = prompts.vaultRequestFormSpec({ kind: vaultKind, title: "Add an item" } as never);
          block.vault = { kind: vaultKind };
        } else block.spec = SPECS[which];
        let autoAnswer: any;
        if ((which === "confirm" || which === "danger") && chance(0.35)) autoAnswer = { actionId: pick(["go", "stop"]), afterMs: pick([2_000, 45_000]) };
        input = { client: clientName, request, block, autoAnswer: autoAnswer ?? null };
        registry.surfaceUiBlock(client, request, block, autoAnswer);
        if (surfacedPrompt(request.id)) blocks.set(JSON.stringify(request.id), block);
      } else if (kind === "prompt") {
        const request = { id: pick(IDS), method: "item/tool/requestUserInput", params: { threadId: thread(), turnId: turn(), itemId: "item-1", questions: chance(0.9) ? questionList() : [] } };
        input = { client: clientName, request };
        registry.surfacePrompt(client, request);
        if (surfacedPrompt(request.id)) blocks.delete(JSON.stringify(request.id));
      } else if (kind === "mcp") {
        const params: any = { threadId: thread(), turnId: turn(), serverName: pick(["github", "codex_apps", "codebot"]), message: pick(["Allow the tool?", ""]) };
        params.mode = pick(["form", "form", "url"]);
        if (params.mode === "url") params.url = "https://example.com/auth";
        if (chance(0.6)) params.requestedSchema = { properties: { token: { type: "string", title: "Token" } }, required: ["token"] };
        if (chance(0.5)) params._meta = { codex_approval_kind: "mcp_tool_call", persist: ["always"] };
        const request = { id: pick(IDS), method: "mcpServer/elicitation/request", params };
        input = { client: clientName, request };
        registry.surfaceMcpElicitation(client, request);
        if (surfacedPrompt(request.id)) blocks.delete(JSON.stringify(request.id));
      } else if (kind === "answer" || kind === "local") {
        const pending = registry.pendingPrompts();
        const special = pending.filter((p: any) => {
          const surfaced = blocks.get(JSON.stringify(p.requestId));
          return surfaced && (surfaced.apiKey || surfaced.vault || surfaced.location);
        });
        const target = special.length && chance(0.5) ? pick(special) : pending.length && chance(0.9) ? pick(pending) : null;
        const block = target ? blocks.get(JSON.stringify(target.requestId)) : undefined;
        const questions = block ? ui.uiBlockFallbackQuestions(block.spec) : (target?.questions ?? []);
        const answers = chance(0.05) ? {} : answersFor(questions);
        if (block?.spec?.type === "confirm" && block.spec.preview && chance(0.3)) answers._preview = [pick(["Dear all,\nhello", ""])];
        const responder = pick([undefined, { privileged: true }, { privileged: false }, { privileged: true, sender: { id: "m1", name: "Mia" } }]);
        if (kind === "answer") {
          const requestId = target ? target.requestId : pick(IDS);
          input = { requestId, answers, responder: responder ?? null };
          await runEffect(registry.respondToPrompt({ requestId, answers } as never, responder as never));
        } else {
          const agentId = target?.agentId ?? pick(["a1", "a2"]);
          const listed = registry.localAttention(agentId);
          const mine = pending.filter((p: any) => p.agentId === agentId);
          const index = target ? mine.findIndex((p: any) => p.requestId === target.requestId) : -1;
          const handle = index >= 0 && chance(0.9) ? listed.prompts[index].requestId : "h-missing";
          input = { agentId, handle, answers };
          res = clone(listed);
          await runEffect(registry.respondToLocalAttention(agentId, { kind: "prompt", requestId: handle, answers } as never));
        }
      } else if (kind === "granted") {
        registry.answerGrantedRequests();
      } else if (kind === "clearTurn") {
        input = { threadId: pick(["t1", "t2", "t3"]), turnId: pick(["turn-1", "turn-2"]), completed: chance(0.5) };
        registry.clearForTurn(input.threadId, input.turnId, input.completed);
      } else if (kind === "release") {
        input = { agentId: pick(["a1", "a2"]), threadId: pick(["pub-t1", "pub-t2", "pub-t3"]), turnId: pick(["turn-1", "turn-2"]) };
        registry.releaseForUserMessage(input.agentId, input.threadId, input.turnId);
      } else if (kind === "closeDetached") {
        input = { agentId: pick(["a1", "a2"]), threadId: pick(["pub-t1", "pub-t2", "pub-t3"]) };
        registry.closeDetachedForUserMessage(input.agentId, input.threadId);
      } else if (kind === "expireDetached") {
        input = { agentId: pick([null, "a1", "a2"]), threadId: pick([null, "pub-t1", "pub-t2"]) };
        registry.expireDetached(input.agentId, input.threadId);
      } else if (kind === "clearPrompts") {
        input = { client: chance(0.6) ? clientName : null };
        registry.clearPrompts(input.client ? client : undefined);
      } else if (kind === "cancel") {
        const ids = [...pendingIds(), ...takeoverIds(), ...IDS];
        input = { client: clientName, requestId: pick(ids), stopped: chance(0.5) };
        registry.cancelRequest(client, input.requestId, input.stopped);
      } else if (kind === "detachOf") {
        input = { provider: pick(["codex", "claude"]) };
        registry.detachPromptsOf(input.provider);
      } else if (kind === "advance") {
        input = { ms: pick([1_000, 5_000, 31_000, 100_000, 650_000]) };
        const target = now + input.ms;
        for (;;) {
          const due = timers.filter((t) => !t.cleared && t.due <= target).sort((a, b) => a.due - b.due || a.seq - b.seq)[0];
          if (!due) break;
          due.cleared = true;
          now = Math.max(now, due.due);
          due.fn();
          await flush();
        }
        now = target;
      } else if (kind === "queries") {
        const requestId = pick([...pendingIds(), ...takeoverIds(), ...IDS]);
        const agentId = pick(["a1", "a2"]);
        input = { requestId, agentId, threadId: pick(["t1", "t2", "pub-t1"]), turnId: pick(["turn-1", "turn-2"]), tabId: pick(["tab-1", "tab-2", null]) };
        res = {
          agentIdForRequest: registry.agentIdForRequest(requestId) ?? null,
          hasAttentionFor: registry.hasAttentionFor(agentId),
          waitsFor: registry.waitsFor(agentId),
          hasAttentionForTurn: registry.hasAttentionForTurn(input.threadId, input.turnId),
          blocks: registry.browserTakeoverBlocks(agentId, input.threadId, input.tabId ?? undefined),
          pendingPrompts: registry.pendingPrompts(),
          runtimeAttention: registry.runtimeAttention(),
          localAttention: registry.localAttention(agentId),
        };
      } else if (kind === "approval") {
        const request = { id: pick(IDS), method: "item/commandExecution/requestApproval", params: { threadId: pick(["t1", "t2"]), turnId: pick(["turn-1", "turn-2"]), command: "ls", cwd: "/work" } };
        input = { client: clientName, request };
        registry.surfaceApproval(client, request, "command");
      } else if (kind === "respondApproval") {
        const ids = registry.runtimeAttention().pendingApprovals.map((a: any) => a.requestId);
        const requestId = ids.length && chance(0.9) ? pick(ids) : pick(IDS);
        const responder = pick([undefined, { owner: true }, { owner: false }]);
        input = { requestId, decision: pick(["accept", "accept", "decline"]), responder: responder ?? null };
        await runEffect(registry.respondToApproval({ requestId, decision: input.decision } as never, responder as never));
      } else if (kind === "takeover") {
        const focused = options.focus === "takeover";
        const tool = pick(["request_takeover", "submit_secret", "submit_secret"]);
        const args: any = {};
        const threadId = pick(["t1", "t1", "t1", "t2", "t2", "t3", "tx"]);
        const owned: Record<string, string> = { t1: "tab-1", t2: "tab-2", t3: "tab-3" };
        const tabId = chance(0.85) && owned[threadId] ? owned[threadId] : pick(["tab-1", "tab-2", "tab-3", "tab-9", undefined]);
        if (tabId) args.tabId = tabId;
        if (tool === "request_takeover" && chance(focused ? 0.8 : 0.4)) args.reason = pick(["sign-in-blocked", "sign-in-blocked", "captcha"]);
        if (tool === "submit_secret" && chance(focused ? 0.7 : 0.5)) args.loginId = pick(["codebot:l1", "codebot:l1", "op:l2", "codebot:zz", ""]);
        if (tool === "submit_secret" && chance(0.4)) args.username = pick(["ada", " Bob ", "carl"]);
        const params: any = { threadId, turnId: pick(["turn-1", "turn-1", "turn-1", "turn-2", "turn-2", ""]), callId: "call-t", tool, arguments: args };
        if (chance(0.97)) params.namespace = "codebot_browser";
        const request: any = { id: pick(IDS), method: "item/tool/call", params };
        if (chance(0.25)) request.answerBeforeMs = pick([3_000, 90_000]);
        if (chance(0.15)) request.subagent = true;
        const call = `call-${++calls}`;
        takeoverCalls.add(call);
        input = { client: clientName, request, call };
        observe(call, Effect.runFork(registry.surfaceBrowserTakeover(client, request)));
      } else if (kind === "takeoverAnswer") {
        const ids = takeoverIds();
        input = { requestId: ids.length && chance(0.9) ? pick(ids) : pick(IDS), decision: pick(["complete", "complete", "cancel"]), fromMember: chance(options.focus === "takeover" ? 0.7 : 0.4) };
        await runEffect(registry.respondToBrowserTakeover({ requestId: input.requestId, decision: input.decision } as never, input.fromMember));
      } else if (kind === "secretAnswer") {
        const pending = registry.runtimeAttention().pendingBrowserTakeovers;
        const withSecret = pending.filter((t: any) => t.secret);
        const target = withSecret.length && chance(0.8) ? pick(withSecret) : pending.length && chance(0.8) ? pick(pending) : null;
        input = {
          requestId: target?.requestId ?? "h-missing",
          agentId: target && chance(0.9) ? target.agentId : "a9",
          decision: pick(["submit", "submit", "cancel", "takeover"]),
          secret: "typed-SECRET",
          saveToVault: chance(0.5),
          vaultCode: pick([null, null, "654321"]),
        };
        const answer: any = { requestId: input.requestId, agentId: input.agentId, decision: input.decision };
        if (input.decision === "submit") answer.secret = input.secret;
        if (input.saveToVault) answer.saveToVault = true;
        await runEffect(registry.respondToBrowserSecret(answer, input.vaultCode ?? undefined));
      } else if (kind === "clearTakeovers") {
        input = { client: chance(0.5) ? clientName : null };
        registry.clearBrowserTakeovers(input.client ? client : undefined);
      } else if (kind === "missingTabs") {
        input = { tabs: TABS.filter(() => chance(0.6)).map((t) => clone(t)) };
        registry.cancelTakeoversForMissingTabs(input.tabs);
      } else if (kind === "interrupt") {
        const waiting = [...fibers.keys()].filter((label) => takeoverCalls.has(label));
        if (waiting.length) {
          input = { call: pick(waiting) };
          Effect.runFork(Fiber.interrupt(fibers.get(input.call)));
        } else input = { call: null };
      } else if (kind === "listVault") {
        const params = toolParams("list_vault_items", {});
        input = { params };
        res = await runEffect(registry.listVaultItems(params));
      } else if (kind === "saveVault") {
        const args = pick([
          () => ({ kind: "login", website: pick(["example.com", "ftp://x.test", "http://192.168.1.1", "  ", "https://"]), ...(chance(0.6) ? { username: "ada" } : {}), ...(chance(0.8) ? { password: pick(["pw-SECRET", "  "]) } : {}), ...(chance(0.3) ? { twoStepKey: pick(["JBSWY3DPEHPK3PXP", "bad", ""]) } : {}) }),
          () => ({ kind: "login", id: "v-1", ...(chance(0.5) ? { username: "ada2" } : {}), ...(chance(0.3) ? { password: "pw2-SECRET" } : {}), ...(chance(0.2) ? { website: "x.com" } : {}), ...(chance(0.2) ? { twoStepKey: "JBSWKEY" } : {}) }),
          () => ({ kind: "card", ...(chance(0.7) ? { id: "card-1" } : {}), ...(chance(0.5) ? { label: "Main" } : {}), ...(chance(0.15) ? { number: "4242" } : {}) }),
          () => ({ kind: "contact", ...(chance(0.4) ? { id: "c-1" } : {}), ...(chance(0.6) ? { fullName: pick(["Ada", "  "]) } : {}), ...(chance(0.3) ? { email: "ada@example.com" } : {}), ...(chance(0.1) ? { password: "x" } : {}) }),
        ])();
        const params = toolParams("save_vault_item", args);
        const person = [chance(0.7), chance(0.7)];
        let asked = 0;
        input = { params, person };
        res = await runEffect(
          registry.saveVaultItem(params, () => {
            const ret = person[asked++] ?? false;
            record({ k: "requestedByPerson", ret });
            return ret;
          }),
        );
      } else if (kind === "requestVault") {
        const args = pick([{ kind: "login", website: "example.com", username: "ada" }, { kind: "card", title: "Your card" }, { kind: "contact", fullName: "Ada" }, { kind: "login", number: "4242" }, { kind: "card", expMonth: 4 }]);
        const params = toolParams("request_vault_item", args);
        const request = providerStops({ id: pick(IDS), method: "item/tool/call", params });
        input = { client: clientName, request, params };
        res = await runEffect(registry.requestVaultItem(client, request, params));
        if (surfacedPrompt(request.id)) {
          const spec = prompts.vaultRequestFormSpec(args as never);
          if (typeof spec !== "string") blocks.set(JSON.stringify(request.id), { spec, vault: { kind: args.kind } });
        }
      } else if (kind === "deleteVault") {
        const params = toolParams("delete_vault_item", { id: pick(["v-1", "v-404"]) });
        input = { params };
        res = await runEffect(registry.deleteVaultItem(params));
      } else if (kind === "listLogins") {
        const params = toolParams("list_logins", { tabId: pick(["tab-1", "tab-2", "tab-3", "tab-9"]) });
        input = { params };
        res = await runEffect(registry.listVaultLogins(params));
      } else if (kind === "cardFill") {
        const params = toolParams("fill_card", {});
        const request: any = { id: pick(IDS), method: "item/tool/call", params };
        const aborted = chance(0.1);
        if (aborted) request.signal = AbortSignal.abort();
        const call = `call-${++calls}`;
        const frames = pick([["https://shop.test"], ["https://shop.test", "https://pay.test"], []]);
        input = { client: clientName, request: { id: request.id, method: request.method, params }, aborted, params, cardId: pick(["card-1", "card-2", "card-9"]), page: "https://shop.test", frames, call };
        const vault = registry.cardVault(client, request, params);
        if (!vault) res = "none";
        else observe(call, Effect.runFork(vault.approve(input.cardId, input.page, frames)));
      }
    } catch (error) {
      thrown = String((error as Error).message);
    }
    await flush();
    ops.push({ kind, input: clone(input), result: clone(res), failure, thrown, settled: clone(settled), now, log: clone(log) });
  }
  scenarios.push({ options, ops });
}

writeFileSync(join(out, "attention-registry.json"), `${JSON.stringify({ start: START, scenarios })}\n`);
const opCount = scenarios.reduce((n, s) => n + s.ops.length, 0);
const kinds: Record<string, number> = {};
for (const s of scenarios) for (const op of s.ops) kinds[op.kind] = (kinds[op.kind] ?? 0) + 1;
console.log("attention-registry:", scenarios.length, "scenarios", opCount, "ops", JSON.stringify(kinds));
