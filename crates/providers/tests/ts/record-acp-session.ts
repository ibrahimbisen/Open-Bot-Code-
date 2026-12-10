// biome-ignore-all lint: recorder script, run by hand with bun; it feeds loose values to the code under test.
// Records wire traces, facade events and request results of the TypeScript AcpAgentClient for the
// session-level behaviors the Rust facade ports: model discovery, resume/load, history, MCP servers,
// steering by prompt, stall handling. Output: tests/fixtures/ts-session-<name>.jsonl and .json.
// Run: bun crates/providers/tests/ts/record-acp-session.ts
import { chmodSync, copyFileSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { DatabaseSync } from "node:sqlite";
import { Effect } from "effect";
import { installFakeAgent } from "../../../../scripts/provider-fakes/host";
import { AcpAgentClient } from "../../../../src/backend/acp-client";
import {
  CURSOR_ACP_FLAVOR,
  customAgentFlavor,
  DEVIN_ACP_FLAVOR,
  KIMI_ACP_FLAVOR,
} from "../../../../src/backend/acp-flavor";
import { OPENCODE_ACP_FLAVOR } from "../../../../src/backend/acp-flavor-opencode";
import { acpSessionSteers, steerAcpSession } from "../../../../src/backend/acp-session-steering";
import { runCauseEffect } from "../../../../src/backend/effect-boundary";
import { kimiSavedSignInCheck } from "../../../../src/backend/kimi-sign-in-check";
import { readKimiUsage } from "../../../../src/backend/kimi-usage";
import {
  hasOpenCodeProviderKey,
  readOpenCodeGoUsage,
  readOpenCodeRefusalStatus,
  readOpenCodeStoredKey,
} from "../../../../src/backend/opencode-usage";
import { providerCall, providerFailure } from "../../../../src/backend/provider-client-effects";

const here = import.meta.dirname;
const fixtures = resolve(here, "../fixtures");
const fixtureImages = join(fixtures, "img");
const tee = join(here, "tee-cli.cjs");
type Json = Record<string, unknown>;

interface Ctx {
  workspace: string;
  events: Json[];
  results: Json[];
  request: (method: string, params: unknown) => Promise<unknown>;
  // Answer the newest open request event that matches `test` (what the app does with `respond`).
  answer: (test: (event: Json) => boolean, result: unknown) => Promise<void>;
  // A client method that is not a request (session settings): recorded as a result like a request.
  sessionSettings: (method: string, params: Json, call: () => Promise<unknown>) => Promise<unknown>;
  waitFor: (test: (event: Json) => boolean, deadlineMs?: number) => Promise<Json>;
  client: AcpAgentClient;
}
interface Spec {
  name: string;
  agent?: Json;
  fake?: string; // a provider-fakes agent instead of the scripted one
  script?: string; // another scripted agent file of this folder (default session-acp-agent.cjs)
  flavor?: unknown; // a flavor object instead of the one chosen by `command`
  command?: string; // flavor by command name
  options?: Record<string, unknown>;
  run: (c: Ctx) => Promise<void>;
}

async function scenario(spec: Spec): Promise<void> {
  const { name } = spec;
  const dir = mkdtempSync(join(tmpdir(), `rec-session-${name}-`));
  const wire = join(dir, "wire.jsonl");
  writeFileSync(wire, "");
  const workspace = join(dir, "ws");
  mkdirSync(workspace);
  let command: string[];
  const env: Record<string, string> = { TEE_OUT: wire };
  if (spec.fake) {
    const launcher = join(dir, "bin", "fake-acp-agent");
    await installFakeAgent(launcher, spec.fake);
    command = [launcher];
    env.FAKE_LOG = join(dir, "fake.jsonl");
  } else {
    const config = join(dir, "agent.json");
    writeFileSync(config, JSON.stringify(spec.agent ?? {}));
    const script = join(dir, "agent.cjs");
    copyFileSync(join(here, spec.script ?? "session-acp-agent.cjs"), script);
    command = [process.execPath, script];
    env.AGENT_CONFIG = config;
  }
  env.TEE_COMMAND = JSON.stringify(command);
  const client = new AcpAgentClient({ executable: tee, version: "", source: "system" }, 20_000, {
    provider: "acp",
    flavor: spec.flavor ?? (spec.command === "devin" ? DEVIN_ACP_FLAVOR : customAgentFlavor(spec.command ?? "fake")),
    label: "fake",
    allowNoModels: true,
    discoveryCwd: () => join(workspace, "disc"),
    argv: [],
    env,
    signInMessage: "sign in",
    ...spec.options,
  } as never);
  const events: Json[] = [];
  const results: Json[] = [];
  const waiters: Array<() => void> = [];
  const push = (event: Json) => {
    events.push(event);
    for (const w of waiters.splice(0)) w();
  };
  client.on("notification", (n) => push({ event: "notification", method: n.method, params: n.params }));
  const requestIds = new Map<Json, string | number>();
  client.on("request", (r) => {
    const event = { event: "request", method: r.method, params: r.params };
    requestIds.set(event, r.id);
    push(event);
  });
  client.on("diagnostic", (message) => push({ event: "diagnostic", message }));
  client.on("exit", (error) => push({ event: "exit", message: error.message }));
  const ctx: Ctx = {
    client,
    workspace,
    events,
    results,
    request: async (method, params) => {
      try {
        const result = await runCauseEffect(client.request(method, params, (v) => v));
        results.push({ method, ok: true, result: result as Json });
        return result;
      } catch (error) {
        results.push({ method, ok: false, error: (error as Error).message });
        throw error;
      }
    },
    sessionSettings: async (method, params, call) => {
      try {
        const result = await call();
        results.push({ method, params, ok: true, result: result as Json });
        return result;
      } catch (error) {
        results.push({ method, params, ok: false, error: (error as Error).message });
        throw error;
      }
    },
    answer: async (test, result) => {
      const hit = await ctx.waitFor((event) => requestIds.has(event) && test(event));
      const id = requestIds.get(hit) ?? "";
      requestIds.delete(hit);
      client.respond(id, result);
    },
    waitFor: async (test, deadlineMs = 15_000) => {
      const deadline = Date.now() + deadlineMs;
      for (;;) {
        const hit = events.find(test);
        if (hit) return hit;
        if (Date.now() > deadline) throw new Error(`${name}: timed out waiting for an event`);
        await new Promise<void>((done) => {
          waiters.push(done);
          setTimeout(done, 100);
        });
      }
    },
  };
  client.start();
  try {
    await spec.run(ctx);
  } finally {
    await new Promise((done) => setTimeout(done, 300));
    await runCauseEffect(client.stop()).catch(() => undefined);
    await new Promise((done) => setTimeout(done, 300));
  }
  const norm = (text: string) =>
    text
      .replaceAll(fixtureImages, "/FIX/img")
      .replaceAll(workspace, "/w")
      .replaceAll(process.execPath, "/BIN")
      .replace(/devin-\d+-/g, "devin-0-")
      .replace(/Bearer [A-Za-z0-9_-]{20,}/g, "Bearer <token>")
      .replace(/127\.0\.0\.1:\d+/g, "127.0.0.1:0");
  const trace = readFileSync(wire, "utf8")
    .split("\n")
    .filter(Boolean)
    .map((line) => JSON.parse(norm(line)) as { dir: string; msg: Json })
    .map((entry) =>
      entry.dir === "out" && entry.msg.method === undefined && entry.msg.id !== undefined
        ? { dir: "respond", result: entry.msg.result ?? null, msg: entry.msg }
        : entry,
    );
  writeFileSync(join(fixtures, `ts-session-${name}.jsonl`), `${trace.map((t) => JSON.stringify(t)).join("\n")}\n`);
  const out = JSON.parse(norm(JSON.stringify({ events, results })));
  writeFileSync(join(fixtures, `ts-session-${name}.json`), `${JSON.stringify(out, null, 1)}\n`);
  rmSync(dir, { recursive: true, force: true });
  console.log(`${name}: ${trace.length} wire lines, ${events.length} events, ${results.length} results`);
}

mkdirSync(fixtures, { recursive: true });
const only = process.argv.slice(2);
const run = (spec: Spec) => (only.length > 0 && !only.includes(spec.name) ? Promise.resolve() : scenario(spec));
const init = (c: Ctx) =>
  c.request("initialize", { clientInfo: { name: "codebot", title: "CodeBot", version: "0.1.0" } });
const completed = (event: Json) => event.event === "notification" && event.method === "turn/completed";

const effortOption = (current: string, values: string[]) => ({
  id: "effort",
  name: "Effort",
  type: "select",
  category: "thought_level",
  currentValue: current,
  options: values.map((v) => ({ value: v, name: v })),
});
const modelOption = (current: string) => ({
  id: "model",
  name: "Model",
  type: "select",
  category: "model",
  currentValue: current,
  options: [
    { value: "m-a", name: "Model A" },
    { value: "m-b", name: "Model B" },
    { value: "m-c", name: "Model C" },
  ],
});

await run({
  name: "discover-config",
  agent: {
    newResult: { configOptions: [modelOption("m-a"), effortOption("medium", ["low", "medium", "high"])] },
    optionsAfter: {
      "m-a": [modelOption("m-a"), effortOption("medium", ["low", "medium", "high"])],
      "m-b": [modelOption("m-b"), effortOption("low", ["low", "medium"])],
      "m-c": [modelOption("m-c"), effortOption("high", ["high", "xhigh", "none"])],
    },
  },
  run: async (c) => {
    await init(c);
    await c.request("model/list", { includeHidden: false });
  },
});

await run({
  name: "discover-listed",
  agent: {
    newResult: {
      models: {
        availableModels: [
          {
            modelId: "x/one",
            name: "One",
            description: "First",
            _meta: { reasoningEfforts: [{ value: "low" }, { value: "high" }], reasoningEffort: "high" },
          },
          { modelId: "x/two", name: "Two", _meta: { supportsReasoningEffort: false } },
          { modelId: "x/one", name: "dup" },
        ],
        currentModelId: "x/one",
      },
    },
  },
  run: async (c) => {
    await init(c);
    await c.request("model/list", { includeHidden: false });
  },
});

await run({
  name: "discover-empty",
  agent: { newResult: {} },
  run: async (c) => {
    await init(c);
    await c.request("model/list", { includeHidden: false });
  },
});

const resumeScenario = (name: string, capabilities: Json, missing: string[], resumeId: string): Spec => ({
  name,
  agent: {
    capabilities,
    missing,
    newResult: {
      models: { availableModels: [{ modelId: "m1", name: "M1" }], currentModelId: "m1" },
      configOptions: [effortOption("medium", ["low", "medium"])],
    },
    loadResult: { models: { availableModels: [{ modelId: "m1", name: "M1" }], currentModelId: "m1" } },
  },
  run: async (c) => {
    await init(c);
    await c.request("thread/start", { cwd: c.workspace, runtimeWorkspaceRoots: [c.workspace] });
    await c
      .request("thread/resume", { threadId: resumeId, cwd: c.workspace, runtimeWorkspaceRoots: [c.workspace] })
      .catch(() => undefined);
  },
});
await run(resumeScenario("resume-load", { loadSession: true }, [], "old-1"));
await run(
  resumeScenario("resume-resume", { loadSession: true, sessionCapabilities: { resume: {}, close: {} } }, [], "old-1"),
);
await run(resumeScenario("resume-missing", { loadSession: true }, ["gone-1"], "gone-1"));
await run(resumeScenario("resume-unsupported", {}, [], "old-1"));

const text = (kind: string, value: string, messageId?: string) => ({
  sessionUpdate: kind,
  content: { type: "text", text: value },
  ...(messageId ? { messageId } : {}),
});
await run({
  name: "history",
  agent: {
    capabilities: { loadSession: true },
    history: [
      text("user_message_chunk", "first q", "u1"),
      text("agent_thought_chunk", "hmm"),
      text("agent_message_chunk", "first ", "a1"),
      text("agent_message_chunk", "answer", "a1"),
      {
        sessionUpdate: "tool_call",
        toolCallId: "t1",
        title: "ls",
        kind: "execute",
        status: "in_progress",
        rawInput: { cmd: "ls" },
      },
      { sessionUpdate: "tool_call_update", toolCallId: "t1", status: "completed", rawOutput: "a.txt" },
      text("agent_message_chunk", "listed", "a2"),
      text("user_message_chunk", "second q", "u2"),
      text("agent_message_chunk", "second a"),
      text("user_message_chunk", "<codebot_steer>\nsecret\n</codebot_steer>\n\nreal third"),
      text("user_message_chunk", "<codebot_saved_memories>\nonly context\n</codebot_saved_memories>"),
      text("user_message_chunk", "third q", "u3"),
      { sessionUpdate: "tool_call", toolCallId: "t9", title: "never done", kind: "read", status: "in_progress" },
    ],
  },
  run: async (c) => {
    await init(c);
    await c.request("thread/read", { threadId: "old-1", includeTurns: true, cwd: c.workspace });
  },
});

await run({
  name: "history-held",
  agent: {
    capabilities: { loadSession: true, sessionCapabilities: { additionalDirectories: {} } },
    history: [text("user_message_chunk", "first q", "u1"), text("agent_message_chunk", "first a", "a1")],
  },
  run: async (c) => {
    await init(c);
    await c.request("thread/resume", {
      threadId: "old-1",
      cwd: c.workspace,
      runtimeWorkspaceRoots: [c.workspace, `${c.workspace}/lib`],
    });
    await c.request("thread/read", { threadId: "old-1", includeTurns: true, cwd: c.workspace });
  },
});

await run({
  name: "history-missing",
  agent: { capabilities: { loadSession: true }, missing: ["gone-1"] },
  run: async (c) => {
    await init(c);
    await c.request("thread/read", { threadId: "gone-1", includeTurns: true, cwd: c.workspace }).catch(() => undefined);
  },
});

const npath = process.execPath;
const mcpConfig = (name: string, extra: Json) => ({
  id: `id-${name}`,
  name,
  transport: "stdio",
  command: npath,
  args: ["--flag"],
  workingDirectory: "",
  env: [
    { key: "PATH", value: "/usr/bin:/bin" },
    { key: "A", value: "1" },
  ],
  envPassthrough: [],
  headers: [],
  url: "",
  enabled: true,
  ...extra,
});
await run({
  name: "mcp",
  agent: { newResult: {}, loadResult: {} },
  options: {
    mcpServers: () => [
      mcpConfig("alpha", {}),
      mcpConfig("web server", {
        transport: "http",
        url: "https://x.example/mcp",
        command: "",
        args: [],
        headers: [{ key: "X-K", value: "v" }],
      }),
      mcpConfig("nope", { command: "/nonexistent/cmd" }),
    ],
    reportMcpDrops: (_provider: string, drops: unknown) => console.log("drops", JSON.stringify(drops)),
  },
  run: async (c) => {
    await init(c);
    await c.request("thread/start", { cwd: c.workspace, runtimeWorkspaceRoots: [c.workspace] });
    await c.request("thread/resume", { threadId: "old-1", cwd: c.workspace, runtimeWorkspaceRoots: [c.workspace] });
  },
});

await run({
  name: "stall",
  agent: {
    prompts: {
      quiet: { updates: [text("agent_message_chunk", "partial")], silent: true },
      "tool-quiet": {
        updates: [{ sessionUpdate: "tool_call", toolCallId: "t1", title: "x", kind: "execute", status: "in_progress" }],
        silent: true,
      },
    },
  },
  options: { turnStallMs: 400 },
  run: async (c) => {
    await init(c);
    const started = (await c.request("thread/start", { cwd: c.workspace, runtimeWorkspaceRoots: [c.workspace] })) as {
      thread: { id: string };
    };
    await c.request("turn/start", {
      threadId: started.thread.id,
      input: [{ type: "text", text: "quiet", text_elements: [] }],
    });
    await c.waitFor(completed);
  },
});

await run({
  name: "steer",
  fake: "devin-steer",
  command: "devin",
  options: {},
  run: async (c) => {
    await init(c);
    const started = (await c.request("thread/start", { cwd: c.workspace, runtimeWorkspaceRoots: [c.workspace] })) as {
      thread: { id: string };
    };
    const turn = (await c.request("turn/start", {
      threadId: started.thread.id,
      input: [{ type: "text", text: "work", text_elements: [] }],
    })) as { turn: { id: string } };
    await c.waitFor((e) => e.event === "notification" && e.method === "item/started");
    await c.request("turn/steer", {
      threadId: started.thread.id,
      expectedTurnId: turn.turn.id,
      input: [{ type: "text", text: "go left", text_elements: [] }],
    });
    await c.waitFor(completed);
    await c
      .request("turn/steer", {
        threadId: started.thread.id,
        expectedTurnId: turn.turn.id,
        input: [{ type: "text", text: "late", text_elements: [] }],
      })
      .catch(() => undefined);
  },
});

// ---- settings, sign-in, slash commands, images, the app's own tool bridge, steering extension ----
const settings = "settings-acp-agent.cjs";
const sel = (id: string, name: string, category: string, current: string, values: string[]) => ({
  id,
  name,
  type: "select",
  category,
  currentValue: current,
  options: values.map((v) => ({ value: v, name: v })),
});
const flag = (id: string, current: boolean) => ({ id, name: id, type: "boolean", currentValue: current });
const turn = (c: Ctx, thread: string, extra: Json = {}, text = "hi") =>
  c.request("turn/start", { threadId: thread, input: [{ type: "text", text, text_elements: [] }], ...extra });
const start = async (c: Ctx, extra: Json = {}) =>
  (
    (await c.request("thread/start", { cwd: c.workspace, runtimeWorkspaceRoots: [c.workspace], ...extra })) as {
      thread: { id: string };
    }
  ).thread.id;
const done = async (c: Ctx, count = 1) => {
  await c.waitFor(() => c.events.filter(completed).length >= count);
  await new Promise((resolve) => setTimeout(resolve, 150));
};
const quiet = <T>(p: Promise<T>) => p.catch(() => undefined);

await run({
  name: "settings-config",
  script: settings,
  agent: {
    generic: true,
    newResult: {
      configOptions: [
        sel("model", "Model", "model", "m-a", ["m-a", "m-b", "m-c"]),
        sel("effort", "Effort", "thought_level", "medium", ["low", "medium", "high"]),
        flag("verbose", false),
        sel("style", "Style", "other", "plain", ["plain", "terse"]),
      ],
    },
    prompts: { "*": { updates: [{ sessionUpdate: "agent_message_chunk", content: { type: "text", text: "ok" } }] } },
  },
  run: async (c) => {
    await init(c);
    const thread = await start(c, { model: "m-b", effort: "high" });
    await turn(c, thread, { model: "m-c", effort: "low", sessionSettings: { verbose: true, style: "terse" } });
    await done(c);
    await quiet(turn(c, thread, { model: "nope" }));
    await quiet(turn(c, thread, { sessionSettings: { verbose: "x" } }));
    await done(c, 2);
    await quiet(turn(c, thread, { sessionSettings: { style: "other" } }));
    await done(c, 3);
    await quiet(turn(c, thread, { sessionSettings: { verbose: 5 } }));
    await c.request("thread/resume", {
      threadId: thread,
      cwd: c.workspace,
      runtimeWorkspaceRoots: [c.workspace],
      model: "m-a",
    });
    await turn(c, thread, { effort: "high" });
    await done(c, 4);
  },
});

const listed = {
  models: {
    availableModels: [
      {
        modelId: "x/one",
        name: "One",
        _meta: { reasoningEfforts: [{ value: "low" }, { value: "high" }], reasoningEffort: "high" },
      },
      { modelId: "x/two", name: "Two", _meta: { supportsReasoningEffort: false } },
    ],
    currentModelId: "x/one",
  },
};
await run({
  name: "settings-set-model",
  script: settings,
  agent: { newResult: listed, prompts: { "*": {} } },
  run: async (c) => {
    await init(c);
    const thread = await start(c, { model: "x/two", effort: "high" });
    await turn(c, thread, { model: "x/one", effort: "low" });
    await done(c);
    await turn(c, thread, { effort: "medium" });
    await done(c, 2);
    await turn(c, thread, { effort: "high" });
    await done(c, 3);
  },
});

await run({
  name: "settings-model-config-id",
  script: settings,
  command: "kiro-cli",
  agent: {
    generic: true,
    newResult: { configOptions: [sel("model", "Model", "model", "m-a", ["m-a", "m-b", "m-c"])] },
    prompts: { "*": {} },
  },
  run: async (c) => {
    await init(c);
    const thread = await start(c, { model: "m-b" });
    await turn(c, thread, { model: "m-b" });
    await done(c);
    await turn(c, thread, { model: "m-c" });
    await done(c, 2);
  },
});

await run({
  name: "settings-model-config-missing",
  script: settings,
  command: "kiro-cli",
  agent: { noConfigMethod: true, newResult: listed, prompts: { "*": {} } },
  run: async (c) => {
    await init(c);
    const thread = await start(c, { model: "x/two" });
    await turn(c, thread, { model: "x/one" });
    await done(c);
  },
});

await run({
  name: "settings-set-model-unsaved",
  script: settings,
  flavor: KIMI_ACP_FLAVOR,
  agent: {
    newResult: listed,
    prompts: { "*": {} },
    setModelError: { code: -32603, message: "Internal error", data: { details: "cannot write config.toml" } },
  },
  run: async (c) => {
    await init(c);
    const thread = await start(c, { model: "x/two" });
    await quiet(turn(c, thread, { model: "x/one" }));
  },
});

await run({
  name: "settings-session",
  script: settings,
  agent: {
    generic: true,
    newResult: {
      configOptions: [
        sel("effort", "Effort", "thought_level", "medium", ["low", "medium", "high"]),
        flag("verbose", false),
        sel("style", "Style", "other", "plain", ["plain", "terse"]),
      ],
    },
    prompts: { "*": { silent: true } },
  },
  run: async (c) => {
    await init(c);
    const thread = await start(c);
    const read = (threadId: string) =>
      c.sessionSettings("codebot/sessionSettings/read", { threadId }, () =>
        runCauseEffect(c.client.readSessionSettings(threadId)),
      );
    const set = (configId: string, value: unknown) =>
      c.sessionSettings("codebot/sessionSettings/set", { threadId: thread, configId, value }, () =>
        runCauseEffect(c.client.setSessionSetting(thread, configId, value as never)),
      );
    await read(thread);
    await set("verbose", true);
    await set("style", "terse");
    await quiet(set("style", "loud"));
    await quiet(set("nope", "x"));
    await turn(c, thread);
    await quiet(set("verbose", false));
    await c.request("turn/interrupt", { threadId: thread });
    await done(c);
  },
});

const account = { email: "a@b.example", planType: "pro" };
await run({
  name: "signin-account",
  script: settings,
  agent: { newResult: listed },
  options: { readAccount: () => Effect.succeed(account) },
  run: async (c) => {
    await init(c);
    await c.request("account/read", { refreshToken: false });
    await c.request("account/rateLimits/read", {});
    await start(c);
  },
});

await run({
  name: "signin-signed-out",
  script: settings,
  agent: { newResult: listed, newErrors: [{ code: -32000, message: "Authentication required" }] },
  options: { readAccount: () => Effect.succeed(account) },
  run: async (c) => {
    await init(c);
    await c.request("account/read", { refreshToken: false });
    await c.request("account/rateLimits/read", {});
    await c.request("model/list", { includeHidden: false });
    await quiet(start(c));
  },
});

await run({
  name: "signin-no-models-signed-out",
  script: settings,
  agent: { newResult: {} },
  options: { allowNoModels: false, noModelsWhenSignedOut: true },
  run: async (c) => {
    await init(c);
    await c.request("account/read", {});
    await quiet(start(c));
  },
});

await run({
  name: "signin-no-models-error",
  script: settings,
  agent: { newResult: {} },
  options: { allowNoModels: false },
  run: async (c) => {
    await quiet(init(c));
  },
});

await run({
  name: "signin-authenticate",
  script: settings,
  agent: { newResult: listed, authMethods: [{ id: "key", name: "Key" }] },
  options: {
    authenticate: (
      connection: { authenticate(r: { methodId: string }): Promise<unknown> },
      initialization: { authMethods?: Array<{ id: string }> },
    ) =>
      initialization.authMethods?.some((method) => method.id === "key")
        ? providerCall(() => connection.authenticate({ methodId: "key" })).pipe(Effect.asVoid)
        : Effect.void,
  },
  run: async (c) => {
    await init(c);
    await c.request("account/read", {});
    await start(c);
  },
});

await run({
  name: "signin-unusable",
  script: settings,
  flavor: CURSOR_ACP_FLAVOR,
  agent: {
    newErrors: [
      { code: -32603, message: "Internal error", data: { message: "Failed to initialize session services" } },
      { code: -32603, message: "Internal error", data: { message: "Failed to initialize session services" } },
    ],
  },
  run: async (c) => {
    await quiet(init(c));
  },
});

await run({
  name: "signin-lost",
  script: settings,
  flavor: CURSOR_ACP_FLAVOR,
  agent: {
    newResult: listed,
    prompts: {
      "*": {
        updates: [
          { sessionUpdate: "agent_message_chunk", content: { type: "text", text: "\n\nPlease sign in to continue" } },
        ],
      },
    },
  },
  run: async (c) => {
    await init(c);
    const thread = await start(c);
    await turn(c, thread);
    await done(c);
    await new Promise((resolve) => setTimeout(resolve, 300));
    await quiet(turn(c, thread));
  },
});

await run({
  name: "signin-auth-text",
  script: settings,
  agent: {
    newResult: listed,
    newErrors: [{ code: -32603, message: "Internal error", data: { details: "401 Unauthorized" } }],
  },
  options: { signInMessage: "please sign in" },
  run: async (c) => {
    await init(c);
    await c.request("account/read", {});
    await quiet(start(c));
  },
});

await run({
  name: "slash-commands",
  script: settings,
  agent: {
    newResult: listed,
    afterNew: [
      {
        sessionUpdate: "available_commands_update",
        availableCommands: [
          { name: "review", description: "Review the changes", input: { hint: "branch" } },
          { name: " ", description: "x" },
          { name: "plan" },
        ],
      },
    ],
    prompts: {
      "*": {
        updates: [
          {
            sessionUpdate: "available_commands_update",
            availableCommands: [{ name: "compact", description: "Compact" }],
          },
        ],
      },
    },
  },
  run: async (c) => {
    await init(c);
    const thread = await start(c);
    await new Promise((done) => setTimeout(done, 200));
    await turn(c, thread);
    await done(c);
    await new Promise((done) => setTimeout(done, 100));
  },
});

const image = (name: string) => ({ type: "localImage", path: join(fixtureImages, name) });
const mention = (name: string) => ({ type: "mention", name, path: join(fixtureImages, name) });
const media = (name: string, caps: Json, options: Json = {}, flavor?: unknown): Spec => ({
  name,
  script: settings,
  agent: { newResult: listed, capabilities: { loadSession: true, promptCapabilities: caps }, prompts: { "*": {} } },
  options,
  flavor,
  run: async (c) => {
    await init(c);
    const thread = await start(c);
    await c.request("turn/start", {
      threadId: thread,
      input: [
        { type: "text", text: "look", text_elements: [] },
        image("dot.png"),
        mention("beep.wav"),
        mention("note.txt"),
        image("dot.png"),
        image("dot.png"),
        image("dot.png"),
        { type: "skill", name: "x", path: "/x" },
      ],
    });
    await done(c);
  },
});
await run(media("images", { audio: true, image: true }));
await run(media("images-no-audio", { image: true }));
await run(media("images-full", { audio: true }, {}, { ...customAgentFlavor("fake"), promptMediaBase64Bytes: 200 }));

// Attachments the agent cannot get: the texts are Node's own (`readFile`/`stat` errors), recorded as they come out of the client.
await run({
  name: "attachment-errors",
  script: settings,
  agent: {
    newResult: listed,
    capabilities: { loadSession: true, promptCapabilities: { audio: true, image: true } },
    prompts: { "*": {} },
  },
  run: async (c) => {
    await init(c);
    const thread = await start(c);
    const at = (name: string) => join(c.workspace, name);
    writeFileSync(at("locked.png"), "x");
    chmodSync(at("locked.png"), 0o000);
    writeFileSync(at("locked.wav"), "x");
    chmodSync(at("locked.wav"), 0o000);
    writeFileSync(at("plain.txt"), "x");
    mkdirSync(at("folder.png"));
    mkdirSync(at("folder.wav"));
    for (const item of [
      { type: "localImage", path: at("missing.png") },
      { type: "localImage", path: at("folder.png") },
      { type: "localImage", path: at("locked.png") },
      { type: "localImage", path: join(at("plain.txt"), "inside.png") },
      { type: "mention", name: "m", path: at("missing.wav") },
      { type: "mention", name: "m", path: at("locked.wav") },
      { type: "mention", name: "m", path: at("folder.wav") },
    ])
      await quiet(
        c.request("turn/start", { threadId: thread, input: [{ type: "text", text: "x", text_elements: [] }, item] }),
      );
    chmodSync(at("locked.png"), 0o600);
    chmodSync(at("locked.wav"), 0o600);
  },
});

// `readUsageText`: a private session, reused by the next read; an empty answer is null; an error is the failure text.
const usageRead = (c: Ctx, prompt: string) =>
  quiet(
    c.sessionSettings("codebot/usageText", { prompt }, () =>
      runCauseEffect(c.client.readUsageText("m", prompt)).then((text) => ({ text })),
    ),
  );
await run({
  name: "usage-text",
  script: settings,
  agent: {
    newResult: listed,
    promptSeq: [
      {
        updates: [
          { sessionUpdate: "agent_message_chunk", content: { type: "text", text: "  5 of " } },
          { sessionUpdate: "agent_thought_chunk", content: { type: "text", text: "hmm" } },
          { sessionUpdate: "agent_message_chunk", content: { type: "text", text: "10 left\n" } },
        ],
      },
      {},
      { error: { code: -32603, message: "usage broke" } },
      { updates: [{ sessionUpdate: "agent_message_chunk", content: { type: "text", text: "back" } }] },
    ],
  },
  run: async (c) => {
    await init(c);
    await usageRead(c, "/usage");
    await usageRead(c, "/usage");
    await usageRead(c, "/usage");
    await usageRead(c, "/usage again");
  },
});
await run({
  name: "usage-text-signed-out",
  script: settings,
  agent: { newResult: listed, newErrors: [{ code: -32000, message: "Authentication required" }] },
  run: async (c) => {
    await init(c);
    await usageRead(c, "/usage");
  },
});

const bridgeTools = [
  { type: "namespace", name: "codebot", tools: [{ type: "function", name: "echo", inputSchema: { type: "object" } }] },
];
const choices = [
  { optionId: "yes", name: "Yes", kind: "allow_once" },
  { optionId: "no", name: "No", kind: "reject_once" },
];
await run({
  name: "bridge",
  script: settings,
  flavor: { ...customAgentFlavor("fake"), bridgeToolsWithoutCard: true, mcpCallInputNamesServer: true },
  agent: {
    newResult: listed,
    prompts: {
      named: {
        permission: {
          toolCall: { toolCallId: "t1", title: "mcp__codebot__echo", kind: "other", status: "pending" },
          options: choices,
        },
      },
      other: {
        permission: {
          toolCall: { toolCallId: "t2", title: "mcp__other__thing", kind: "other", status: "pending" },
          options: choices,
        },
      },
      server: {
        permission: {
          toolCall: {
            toolCallId: "t3",
            title: "call",
            kind: "execute",
            status: "pending",
            rawInput: { ServerName: "codebot", ToolName: "echo" },
          },
          options: choices,
        },
      },
      command: {
        permission: {
          toolCall: {
            toolCallId: "t4",
            title: "ls",
            kind: "execute",
            status: "pending",
            rawInput: { CommandLine: "ls" },
          },
          options: choices,
        },
      },
    },
  },
  run: async (c) => {
    await init(c);
    const thread = await start(c, { dynamicTools: bridgeTools });
    await turn(c, thread, {}, "named");
    await done(c);
    await turn(c, thread, {}, "other");
    await c.answer((e) => e.method === "item/permissions/requestApproval", { permissions: { other: true } });
    await done(c, 2);
    await turn(c, thread, {}, "server");
    await done(c, 3);
    await turn(c, thread, {}, "command");
    await c.answer((e) => e.method === "item/commandExecution/requestApproval", { decision: "decline" });
    await done(c, 4);
    await c.request("thread/resume", {
      threadId: thread,
      cwd: c.workspace,
      runtimeWorkspaceRoots: [c.workspace],
      dynamicTools: bridgeTools,
    });
  },
});

await run({
  name: "steer-extension",
  script: settings,
  agent: {
    newResult: listed,
    initExtra: { _meta: { steering: { supported: true } } },
    prompts: {
      work: {
        updates: [{ sessionUpdate: "tool_call", toolCallId: "t1", title: "x", kind: "read", status: "in_progress" }],
        silent: true,
      },
    },
  },
  options: { steer: steerAcpSession, steers: acpSessionSteers },
  run: async (c) => {
    await init(c);
    const list = (await c.request("model/list", { includeHidden: false })) as Json;
    const thread = await start(c);
    const started = (await turn(c, thread, {}, "work")) as { turn: { id: string } };
    await c.waitFor((e) => e.event === "notification" && e.method === "item/started");
    const steer = (text: string, id = started.turn.id) =>
      c.request("turn/steer", {
        threadId: thread,
        expectedTurnId: id,
        clientUserMessageId: "m1",
        input: [{ type: "text", text, text_elements: [] }],
      });
    await steer("go left");
    await quiet(steer("wrong turn", "other-turn"));
    await c.request("turn/interrupt", { threadId: thread });
    await done(c);
    await quiet(steer("late"));
    if (list.steersTurns !== true) throw new Error("steersTurns missing");
  },
});

// ---- developer instructions, turn context, release, computer use ----
const ok = (text = "ok") => ({ updates: [{ sessionUpdate: "agent_message_chunk", content: { type: "text", text } }] });
const usage = (used: number) => ({ sessionUpdate: "usage_update", used, size: 5000 });
const context = (stored: number, texts: string[]) => ({
  memoryContext: {
    memories: texts.map((text, i) => ({ id: `m${i}`, text, origin: "manual" })),
    storedCount: stored,
    limit: 100,
  },
});
await run({
  name: "instructions",
  script: settings,
  agent: {
    newResult: listed,
    promptSeq: [
      { updates: [...ok().updates, usage(1000)] },
      { ...ok(), late: [usage(100)] },
      ok(),
      { error: { code: -32603, message: "boom" } },
      ok(),
      ok(),
      ok(),
      ok(),
    ],
  },
  run: async (c) => {
    await init(c);
    const open = {
      developerInstructions: "be brief",
      turnStyleReminder: true,
      savedLogins: true,
      ...context(2, ["likes tea", "no coffee"]),
    };
    const thread = await start(c, open);
    await turn(c, thread, {}, "one");
    await done(c, 1);
    await turn(c, thread, {}, "two");
    await done(c, 2);
    await new Promise((resolve) => setTimeout(resolve, 200));
    await turn(c, thread, {}, "three after compaction");
    await done(c, 3);
    await quiet(turn(c, thread, {}, "four fails"));
    await done(c, 4);
    await turn(c, thread, {}, "five after failure");
    await done(c, 5);
    await turn(c, thread, {}, "/help me");
    await done(c, 6);
    await turn(c, thread, {}, "seven after command");
    await done(c, 7);
    await c.request("thread/resume", {
      threadId: thread,
      cwd: c.workspace,
      runtimeWorkspaceRoots: [c.workspace],
      ...open,
      developerInstructions: "be long",
      ...context(3, ["likes tea", "no coffee", "new"]),
    });
    await turn(c, thread, {}, "eight after resume");
    await done(c, 8);
    await c.sessionSettings("codebot/releaseThread", { threadId: thread }, () =>
      runCauseEffect(c.client.releaseThread(thread)).then(() => ({})),
    );
  },
});

await run({
  name: "instructions-refresh",
  script: settings,
  agent: { newResult: listed, prompts: { "*": ok() } },
  run: async (c) => {
    await init(c);
    const thread = await start(c, { developerInstructions: "stay" });
    for (let i = 1; i <= 12; i += 1) {
      await turn(c, thread, {}, `p${i}`);
      await done(c, i);
    }
  },
});

// ---- idle release: the 5 minute timer is shortened to 400 ms for the scenarios that follow ----
const realSetTimeout = globalThis.setTimeout;
let shortIdle = false;
(globalThis as { setTimeout: unknown }).setTimeout = ((fn: () => void, ms?: number, ...rest: unknown[]) =>
  realSetTimeout(fn, shortIdle && ms === 5 * 60_000 ? 400 : ms, ...rest)) as typeof setTimeout;
const pause = (ms: number) => new Promise((resolve) => realSetTimeout(resolve, ms));
const closable = { loadSession: true, sessionCapabilities: { close: {} } };
const releaseIdle = (c: Ctx) =>
  c.sessionSettings("codebot/releaseIdle", {}, () => runCauseEffect(c.client.releaseIdleThreads()).then(() => ({})));
await run({
  name: "idle-release",
  script: settings,
  agent: { newResult: listed, capabilities: closable, prompts: { "*": ok() } },
  run: async (c) => {
    shortIdle = true;
    await init(c);
    const thread = await start(c, { developerInstructions: "be brief" });
    await turn(c, thread, {}, "one");
    await done(c, 1);
    await pause(1200);
    await c.request("turn/interrupt", { threadId: thread });
    await c.sessionSettings(
      "codebot/sessionSettings/read",
      { threadId: thread },
      () => runCauseEffect(c.client.readSessionSettings(thread)) as Promise<unknown>,
    );
    await turn(c, thread, {}, "two after release");
    await done(c, 2);
    await releaseIdle(c);
    await pause(200);
    await turn(c, thread, {}, "three after forced release");
    await done(c, 3);
    await c.sessionSettings("codebot/releaseThread", { threadId: thread }, () =>
      runCauseEffect(c.client.releaseThread(thread)).then(() => ({})),
    );
    shortIdle = false;
  },
});
await run({
  name: "idle-limit",
  script: settings,
  agent: { newResult: listed, capabilities: closable, prompts: { "*": ok() } },
  run: async (c) => {
    shortIdle = false;
    await init(c);
    const first = await start(c);
    const second = await start(c);
    await turn(c, first, {}, "a1");
    await done(c, 1);
    await turn(c, second, {}, "b1");
    await done(c, 2);
    await pause(200);
    await turn(c, first, {}, "a2 wakes the first");
    await done(c, 3);
    await pause(200);
    await c.sessionSettings("codebot/releaseThread", { threadId: first }, () =>
      runCauseEffect(c.client.releaseThread(first)).then(() => ({})),
    );
    await c.sessionSettings("codebot/releaseThread", { threadId: second }, () =>
      runCauseEffect(c.client.releaseThread(second)).then(() => ({})),
    );
  },
});
await run({
  name: "idle-reload-note",
  script: settings,
  flavor: { ...customAgentFlavor("fake"), restartNoticeOnReload: true },
  agent: { newResult: listed, capabilities: closable, prompts: { "*": ok() } },
  run: async (c) => {
    await init(c);
    const thread = await start(c);
    await turn(c, thread, {}, "one");
    await done(c, 1);
    await releaseIdle(c);
    await pause(200);
    await turn(c, thread, {}, "/help after release");
    await done(c, 2);
    await turn(c, thread, {}, "three keeps the note for the first prompt");
    await done(c, 3);
    await turn(c, thread, {}, "four");
    await done(c, 4);
    await c.sessionSettings("codebot/releaseThread", { threadId: thread }, () =>
      runCauseEffect(c.client.releaseThread(thread)).then(() => ({})),
    );
  },
});
shortIdle = false;

await run({
  name: "computer-use-change",
  script: settings,
  agent: {
    newResult: listed,
    capabilities: { loadSession: true, sessionCapabilities: { close: {} } },
    prompts: { "*": ok() },
  },
  run: async (c) => {
    await init(c);
    const thread = await start(c, { developerInstructions: "x" });
    await turn(c, thread, {}, "one");
    await done(c, 1);
    await c.request("thread/resume", {
      threadId: thread,
      cwd: c.workspace,
      runtimeWorkspaceRoots: [c.workspace],
      computerUse: false,
      developerInstructions: "x",
    });
    await turn(c, thread, {}, "two");
    await done(c, 2);
    await c.sessionSettings("codebot/releaseThread", { threadId: thread }, () =>
      runCauseEffect(c.client.releaseThread(thread)).then(() => ({})),
    );
  },
});

const backgroundAgent = "background-acp-agent.cjs";
const kimi = customAgentFlavor("kimi");
const chunk = (value: string, messageId?: string) => ({
  sessionUpdate: "agent_message_chunk",
  ...(messageId ? { messageId } : {}),
  content: { type: "text", text: value },
});
const task = (id: string) => ({
  sessionUpdate: "tool_call",
  toolCallId: id,
  title: "Task",
  kind: "execute",
  status: "in_progress",
  rawInput: { command: "sleep 30", run_in_background: true },
});
const taskDone = (id: string) => ({
  sessionUpdate: "tool_call_update",
  toolCallId: id,
  status: "completed",
  rawOutput: { task_id: "bg-1" },
});
const liveTurn = [chunk("Starting the task.", "m1"), task("1:task-a"), taskDone("1:task-a"), chunk("Waiting for it.")];
const replayed = [
  { sessionUpdate: "user_message_chunk", content: { type: "text", text: "start task" } },
  chunk("Starting the task.", "m1"),
  task("3:task-a"),
  taskDone("3:task-a"),
  chunk("Waiting for it."),
];
const unpromptedStarted = (event: Json) =>
  event.event === "notification" && event.method === "turn/started" && (event.params as Json).unprompted === true;
const finished = [
  chunk("The task finished."),
  {
    sessionUpdate: "tool_call",
    toolCallId: "4:check",
    title: "Check",
    kind: "read",
    status: "in_progress",
    rawInput: { path: "out.txt" },
  },
  { sessionUpdate: "tool_call_update", toolCallId: "4:check", status: "completed", rawOutput: { ok: true } },
  chunk("Result is 42.", "m8"),
  chunk("All done.", "m9"),
];
await run({
  name: "background-task",
  script: backgroundAgent,
  flavor: kimi,
  agent: {
    prompts: { "start task": { updates: liveTurn } },
    updatedAt: ["u1", "u2", "u3"],
    loads: [
      { updates: replayed },
      { updates: [...replayed, ...finished] },
      { updates: [...replayed, ...finished, chunk(" Bye.", "m9")] },
    ],
  },
  run: async (c) => {
    await init(c);
    const thread = await start(c);
    await turn(c, thread, {}, "start task");
    await done(c, 1);
    await c.waitFor(unpromptedStarted, 20_000);
    await quiet(turn(c, thread, {}, "while it works"));
    await c.waitFor(() => c.events.filter(completed).length >= 2, 40_000);
  },
});
const working = [
  ...replayed,
  chunk("Working."),
  {
    sessionUpdate: "tool_call",
    toolCallId: "4:long",
    title: "Long",
    kind: "execute",
    status: "in_progress",
    rawInput: { command: "make" },
  },
];
await run({
  name: "background-interrupt",
  script: backgroundAgent,
  flavor: kimi,
  agent: {
    prompts: { "start task": { updates: liveTurn } },
    updatedAt: ["u1", "u2", "u3"],
    loads: [
      { updates: replayed },
      { updates: working },
      {
        updates: [
          ...working,
          { sessionUpdate: "tool_call_update", toolCallId: "4:long", status: "completed", rawOutput: { ok: true } },
          chunk("Late result.", "m10"),
        ],
      },
    ],
  },
  run: async (c) => {
    await init(c);
    const thread = await start(c);
    await turn(c, thread, {}, "start task");
    await done(c, 1);
    const begun = await c.waitFor(unpromptedStarted, 20_000);
    await c.waitFor(
      (e) =>
        e.event === "notification" && e.method === "item/started" && ((e.params as Json).item as Json).id === "4:long",
      20_000,
    );
    const turnId = ((begun.params as Json).turn as Json).id;
    await c.request("turn/interrupt", { threadId: thread, turnId });
    await pause(5_000);
    await c.request("turn/interrupt", { threadId: thread, turnId });
    await c.request("turn/interrupt", { threadId: thread });
    await quiet(c.request("turn/interrupt", { threadId: "missing", turnId: "t" }));
  },
});
const shellTurn = [
  chunk("Starting.", "m1"),
  {
    sessionUpdate: "tool_call",
    toolCallId: "t-shell",
    title: "Shell",
    kind: "execute",
    status: "in_progress",
    rawInput: { command: "serve" },
  },
  {
    sessionUpdate: "tool_call_update",
    toolCallId: "t-shell",
    status: "completed",
    rawOutput: { output: "started", metadata: { status: "running", shellID: "sh-1" } },
  },
];
await run({
  name: "background-replay-error",
  script: backgroundAgent,
  flavor: kimi,
  agent: {
    prompts: { "start server": { updates: shellTurn } },
    updatedAt: ["u1", "u2"],
    loads: [
      { updates: shellTurn },
      { error: { code: -32603, message: "Internal error", data: { details: "disk busy" } } },
      { updates: [...shellTurn, chunk("Server is up.", "m2")] },
    ],
  },
  run: async (c) => {
    await init(c);
    const thread = await start(c);
    await turn(c, thread, {}, "start server");
    await done(c, 1);
    await c.waitFor(() => c.events.filter(completed).length >= 2, 40_000);
  },
});

const staleCapabilities = { loadSession: true, sessionCapabilities: { close: {}, resume: {} } };
const stale = { error: { code: -32600, message: "Session changed on disk", data: { code: "session.stale" } } };
const staleRun = async (c: Ctx) => {
  await init(c);
  const thread = await start(c);
  await turn(c, thread, {}, "hi");
  await done(c, 1);
};
await run({
  name: "stale-session-reopened",
  script: backgroundAgent,
  flavor: kimi,
  agent: { capabilities: staleCapabilities, prompts: { hi: [stale, { updates: [chunk("Hello again.", "m1")] }] } },
  run: staleRun,
});
await run({
  name: "stale-session-again",
  script: backgroundAgent,
  flavor: kimi,
  agent: { capabilities: staleCapabilities, prompts: { hi: [stale, stale] } },
  run: staleRun,
});
await run({
  name: "stale-session-resume-fails",
  script: backgroundAgent,
  flavor: kimi,
  agent: {
    capabilities: staleCapabilities,
    prompts: { hi: [stale] },
    resumeError: { code: -32603, message: "Internal error" },
  },
  run: staleRun,
});
await run({
  name: "stale-session-no-resume",
  script: backgroundAgent,
  flavor: kimi,
  agent: { capabilities: { loadSession: true, sessionCapabilities: { close: {} } }, prompts: { hi: [stale] } },
  run: staleRun,
});

const lifeCapabilities = { loadSession: true, sessionCapabilities: { close: {}, resume: {} } };
const running = (id: string) => ({
  sessionUpdate: "tool_call",
  toolCallId: id,
  title: "Run",
  kind: "execute",
  status: "in_progress",
  rawInput: { command: "sleep 60" },
});
const itemStarted = (id: string) => (e: Json) =>
  e.event === "notification" && e.method === "item/started" && ((e.params as Json).item as Json).id === id;
const turnIdOf = (started: unknown) => ((started as Json).turn as Json).id as string;
const slowTurn = { updates: [chunk("Working."), running("t1")], hang: true };
const back = { updates: [chunk("Back.")] };
const stopSlow = async (c: Ctx) => {
  await init(c);
  const thread = await start(c);
  const slow = await turn(c, thread, {}, "slow");
  await c.waitFor(itemStarted("t1"));
  await c.request("turn/interrupt", { threadId: thread, turnId: turnIdOf(slow) });
  return { thread, turnId: turnIdOf(slow) };
};
await run({
  name: "stop-grace-abandon",
  script: backgroundAgent,
  agent: {
    capabilities: lifeCapabilities,
    prompts: { slow: slowTurn, next: back },
    answerHungOn: { "session/resume": "cancelled" },
  },
  run: async (c) => {
    const { thread, turnId } = await stopSlow(c);
    await quiet(turn(c, thread, {}, "next"));
    await c.request("turn/interrupt", { threadId: thread, turnId });
    await c.waitFor(completed, 20_000);
    await c.request("turn/interrupt", { threadId: thread, turnId });
    await turn(c, thread, {}, "next");
    await done(c, 2);
  },
});
await run({
  name: "stop-grace-answered",
  script: backgroundAgent,
  agent: {
    capabilities: lifeCapabilities,
    prompts: { slow: slowTurn, next: { ...back, delayMs: 11_000 } },
    onCancel: [{ answer: "cancelled" }],
  },
  run: async (c) => {
    const { thread } = await stopSlow(c);
    await done(c, 1);
    await turn(c, thread, {}, "next");
    await c.waitFor(() => c.events.filter(completed).length >= 2, 20_000);
  },
});
await run({
  name: "stop-grace-load",
  script: backgroundAgent,
  agent: {
    capabilities: { loadSession: true, sessionCapabilities: { close: {} } },
    prompts: { slow: slowTurn, next: back },
    loads: [
      {
        updates: [{ sessionUpdate: "user_message_chunk", content: { type: "text", text: "slow" } }, chunk("Working.")],
      },
    ],
    answerHungOn: { "session/close": "cancelled" },
  },
  run: async (c) => {
    const { thread } = await stopSlow(c);
    await c.waitFor(completed, 20_000);
    await turn(c, thread, {}, "next");
    await done(c, 2);
  },
});
const stillActive = { code: -32602, message: "Session is already active" };
const stopThenNext = async (c: Ctx) => {
  const { thread } = await stopSlow(c);
  await c.waitFor(completed, 20_000);
  await quiet(turn(c, thread, {}, "next"));
  await pause(300);
};
await run({
  name: "stop-grace-still-active",
  script: backgroundAgent,
  agent: {
    capabilities: lifeCapabilities,
    prompts: { slow: slowTurn, next: back },
    resumeErrors: [stillActive, null],
    answerHungOn: { "session/close": "cancelled" },
  },
  run: stopThenNext,
});
await run({
  name: "stop-grace-still-busy",
  script: backgroundAgent,
  agent: { capabilities: lifeCapabilities, prompts: { slow: slowTurn, next: back }, resumeErrors: [stillActive] },
  run: stopThenNext,
});
await run({
  name: "stop-grace-still-kept",
  script: backgroundAgent,
  agent: {
    capabilities: lifeCapabilities,
    prompts: { slow: slowTurn, next: back },
    resumeErrors: [stillActive],
    onCancel: [{}, { answer: "cancelled" }],
  },
  run: stopThenNext,
});
const askLater = {
  afterMs: 11_000,
  requests: [
    {
      method: "session/request_permission",
      params: {
        toolCall: { toolCallId: "t9", title: "Run", kind: "execute", status: "pending" },
        options: [
          { optionId: "yes", name: "Allow", kind: "allow_once" },
          { optionId: "no", name: "Deny", kind: "reject_once" },
        ],
      },
    },
  ],
};
await run({
  name: "stop-grace-asks-after",
  script: backgroundAgent,
  agent: { capabilities: lifeCapabilities, prompts: { slow: slowTurn }, onCancel: [askLater] },
  run: async (c) => {
    await stopSlow(c);
    await c.waitFor(completed, 20_000);
    await pause(2_500);
  },
});
const failedRead = (id: string) => [
  {
    sessionUpdate: "tool_call",
    toolCallId: id,
    title: "Read",
    kind: "read",
    status: "in_progress",
    rawInput: { path: "a.txt" },
  },
  { sessionUpdate: "tool_call_update", toolCallId: id, status: "failed", rawOutput: { error: "denied" } },
];
await run({
  name: "tool-loop-abandon",
  script: backgroundAgent,
  agent: {
    capabilities: lifeCapabilities,
    prompts: { loop: { updates: ["r1", "r2", "r3", "r4", "r5"].flatMap(failedRead), hang: true }, next: back },
    answerHungOn: { "session/resume": "cancelled" },
  },
  run: async (c) => {
    await init(c);
    const thread = await start(c);
    await turn(c, thread, {}, "loop");
    await done(c, 1);
    await turn(c, thread, {}, "next");
    await done(c, 2);
  },
});
const promptUsage = { inputTokens: 5, outputTokens: 0, totalTokens: 5 };
await run({
  name: "cancelled-unstarted",
  script: backgroundAgent,
  agent: {
    capabilities: lifeCapabilities,
    prompts: { hi: [{ result: { stopReason: "cancelled", usage: promptUsage } }, { updates: [chunk("Hi.")] }] },
  },
  run: staleRun,
});
await run({
  name: "cancelled-unstarted-twice",
  script: backgroundAgent,
  agent: {
    capabilities: lifeCapabilities,
    prompts: {
      hi: [{ result: { stopReason: "cancelled", usage: promptUsage } }, { result: { stopReason: "cancelled" } }],
    },
  },
  run: staleRun,
});
await run({
  name: "stall-abandon",
  script: backgroundAgent,
  options: { turnStallMs: 1500 },
  agent: {
    capabilities: lifeCapabilities,
    prompts: { slow: { hang: true }, next: back },
    answerHungOn: { "session/resume": "cancelled" },
  },
  run: async (c) => {
    await init(c);
    const thread = await start(c);
    await turn(c, thread, {}, "slow");
    await done(c, 1);
    await turn(c, thread, {}, "next");
    await done(c, 2);
  },
});
const hermes = customAgentFlavor("hermes");
const hermesInfo = { name: "hermes-agent", version: "0.30.0" };
const lost = (details: string) => ({ error: { code: -32603, message: "Internal error", data: { details } } });
await run({
  name: "lost-turn-resent",
  script: backgroundAgent,
  flavor: hermes,
  agent: {
    agentInfo: hermesInfo,
    capabilities: lifeCapabilities,
    prompts: {
      hi: [lost("unknown_execution: the gateway restarted (nothing was submitted)"), { updates: [chunk("Hi.")] }],
    },
  },
  run: staleRun,
});
await run({
  name: "lost-turn-submitted",
  script: backgroundAgent,
  flavor: hermes,
  agent: {
    agentInfo: hermesInfo,
    capabilities: lifeCapabilities,
    prompts: { hi: [lost("unknown_execution: the gateway restarted"), { updates: [chunk("Hi.")] }] },
  },
  run: staleRun,
});
await run({
  name: "lost-turn-discard-fails",
  script: backgroundAgent,
  flavor: hermes,
  agent: {
    agentInfo: hermesInfo,
    capabilities: lifeCapabilities,
    discardExit: 3,
    prompts: {
      hi: [lost("unknown_execution: the gateway restarted (nothing was submitted)"), { updates: [chunk("Hi.")] }],
    },
  },
  run: staleRun,
});
await run({
  name: "lost-turn-twice",
  script: backgroundAgent,
  flavor: hermes,
  agent: {
    agentInfo: hermesInfo,
    capabilities: lifeCapabilities,
    prompts: { hi: [lost("unknown_execution: the gateway restarted (nothing was submitted)")] },
  },
  run: staleRun,
});
const forcedClose = { loadSession: true, sessionCapabilities: { close: { _meta: { "cognition.ai/force": true } } } };
await run({
  name: "resume-forced-close",
  script: backgroundAgent,
  agent: { capabilities: forcedClose, prompts: { next: back } },
  run: async (c) => {
    await init(c);
    const thread = (
      (await c.request("thread/resume", {
        threadId: "old-1",
        cwd: c.workspace,
        runtimeWorkspaceRoots: [c.workspace],
      })) as { thread: { id: string } }
    ).thread.id;
    await turn(c, thread, {}, "next");
    await done(c, 1);
  },
});
await run({
  name: "resume-twice-at-once",
  script: backgroundAgent,
  agent: { capabilities: lifeCapabilities },
  run: async (c) => {
    await init(c);
    const open = { threadId: "old-1", cwd: c.workspace, runtimeWorkspaceRoots: [c.workspace] };
    await Promise.all([c.request("thread/resume", open), c.request("thread/resume", open)]);
  },
});

// ---- Kimi subagent cards (`subagentTools: ["Agent"]`): start, change, end, fail, background, content input, release ----
const agentCall = (id: string, input: Json, extra: Json = {}) => ({
  sessionUpdate: "tool_call",
  toolCallId: id,
  title: "Agent",
  kind: "other",
  status: "in_progress",
  rawInput: input,
  ...extra,
});
const agentUpdate = (id: string, fields: Json) => ({ sessionUpdate: "tool_call_update", toolCallId: id, ...fields });
const explore = { description: "Look around", prompt: "List the files", subagent_type: "explorer" };
const contentText = (text: string) => [{ type: "content", content: { type: "text", text } }];
const kimiSubagentPrompts = {
  delegate: {
    updates: [
      agentCall("a1", explore),
      agentUpdate("a1", {
        status: "in_progress",
        rawInput: { ...explore, description: "Look around more", prompt: "List all files" },
      }),
      agentUpdate("a1", { status: "completed", rawOutput: { output: "Found 3 files." } }),
      chunk("Done."),
    ],
  },
  fail: {
    updates: [
      agentCall("a2", { description: "Try", prompt: "p" }),
      agentUpdate("a2", { status: "failed", rawOutput: { error: "Boom." } }),
      chunk("It failed."),
    ],
  },
  open: {
    updates: [
      agentCall("a3", { description: "Still going", prompt: "p", agent: "coder" }),
      chunk("Answer while it runs."),
    ],
  },
  background: {
    updates: [
      agentCall("a4", { description: "Bg", prompt: "p", run_in_background: true }),
      agentCall("a5", { description: "Fg", prompt: "p" }),
      agentUpdate("a5", { status: "in_progress", rawInput: { description: "Fg", prompt: "p", background: true } }),
      chunk("Background."),
    ],
  },
  content: {
    updates: [
      {
        sessionUpdate: "tool_call",
        toolCallId: "a6",
        title: "Agent",
        kind: "other",
        status: "pending",
        content: contentText('{"title":"From content","task":"do it","role":"helper"}'),
      },
      agentUpdate("a6", { status: "completed", content: contentText("Report from content.") }),
      chunk("Content."),
    ],
  },
  ended: {
    updates: [
      agentUpdate("zz", { status: "completed", rawOutput: "x" }),
      {
        sessionUpdate: "tool_call",
        toolCallId: "a7",
        title: "Agent",
        kind: "other",
        status: "completed",
        rawInput: explore,
        rawOutput: "already done",
      },
      agentCall("a8", explore, { title: "Search" }),
      chunk("Ended."),
    ],
  },
  text: {
    updates: [
      agentCall("a9", { description: "Text out", prompt: "p" }),
      agentUpdate("a9", { status: "completed", rawOutput: "plain text result" }),
      chunk("Text."),
    ],
  },
  hold: { updates: [agentCall("h1", explore)], silent: true },
  many: {
    updates: [
      ...Array.from({ length: 26 }, (_, i) => agentCall(`m${i}`, { description: `Task ${i}`, prompt: "p" })),
      ...Array.from({ length: 26 }, (_, i) => agentUpdate(`m${i}`, { status: "completed", rawOutput: `r${i}` })),
      chunk("Many."),
    ],
  },
};
await run({
  name: "kimi-subagents",
  flavor: KIMI_ACP_FLAVOR,
  agent: { prompts: kimiSubagentPrompts },
  run: async (c) => {
    await init(c);
    const thread = await start(c);
    const names = ["delegate", "fail", "open", "background", "content", "ended", "text"];
    for (const [index, name] of names.entries()) {
      await turn(c, thread, {}, name);
      await done(c, index + 1);
    }
  },
});
await run({
  name: "kimi-subagents-many",
  flavor: KIMI_ACP_FLAVOR,
  agent: { prompts: kimiSubagentPrompts },
  run: async (c) => {
    await init(c);
    const thread = await start(c);
    await turn(c, thread, {}, "many");
    await done(c);
  },
});
await run({
  name: "kimi-subagent-release",
  flavor: KIMI_ACP_FLAVOR,
  agent: { capabilities: lifeCapabilities, prompts: kimiSubagentPrompts },
  run: async (c) => {
    await init(c);
    const thread = await start(c);
    await turn(c, thread, {}, "hold");
    await c.waitFor((e) => e.event === "notification" && e.method === "turn/subagents/updated");
    await c.sessionSettings("codebot/releaseThread", { threadId: thread }, () =>
      runCauseEffect(c.client.releaseThread(thread)).then(() => ({})),
    );
    await c.waitFor(
      () => c.events.filter((e) => e.event === "notification" && e.method === "turn/subagents/updated").length >= 2,
    );
  },
});
await run({
  name: "kimi-subagent-stop",
  flavor: KIMI_ACP_FLAVOR,
  agent: { capabilities: lifeCapabilities, prompts: kimiSubagentPrompts },
  run: async (c) => {
    await init(c);
    const thread = await start(c);
    await turn(c, thread, {}, "hold");
    await c.waitFor((e) => e.event === "notification" && e.method === "turn/subagents/updated");
  },
});

// ---- Kimi account readers in the client (savedSignInCheck of the Python CLI, readRateLimits) with a scripted fetch;
// each scenario adds the fetches it made as a "kimi/fetches" result ----
const KIMI_API = "https://api.kimi.com/coding/v1";
const KIMI_MODEL = "kimi-code/kimi-for-coding";
const KIMI_LATER = 4_102_444_800;
const KIMI_PAST = 1_000_000_000;
const kimiModels = (model: string) => ({
  models: { availableModels: [{ modelId: model, name: "Kimi" }], currentModelId: model },
});
const kimiShare = (expiresAt: number) => {
  const share = mkdtempSync(join(tmpdir(), "kimi-share-"));
  mkdirSync(join(share, "credentials"), { recursive: true });
  writeFileSync(
    join(share, "config.toml"),
    `default_model = "${KIMI_MODEL}"\n\n[providers."managed:kimi-code"]\ntype = "kimi"\n\n[providers."managed:kimi-code".oauth]\nstorage = "file"\nkey = "oauth/kimi-code"\n`,
  );
  writeFileSync(
    join(share, "credentials", "kimi-code.json"),
    JSON.stringify({ access_token: "tok-a", refresh_token: "ref-a", expires_at: expiresAt }),
  );
  return share;
};
type KimiReply = { status: number; body?: Json };
const kimiUsageBody = {
  usage: { limit: "100", used: "25", remaining: "75", resetTime: "2026-12-17T00:00:00Z" },
  limits: [
    {
      window: { duration: 300, timeUnit: "TIME_UNIT_MINUTE" },
      detail: { limit: "50", remaining: "10", resetTime: "2026-12-10T15:00:00Z" },
    },
  ],
};
const kimiRun = async (spec: {
  name: string;
  share: string;
  model?: string;
  replies: Record<string, KimiReply[]>;
  profile?: boolean;
  prompts: Json;
  run: (c: Ctx) => Promise<void>;
}) => {
  const left = new Map(Object.entries(spec.replies).map(([url, list]) => [url, [...list]]));
  const fetches: Json[] = [];
  const saved = globalThis.fetch;
  globalThis.fetch = (async (input: unknown, init?: { headers?: Record<string, string> }) => {
    const url = String(input instanceof Request ? input.url : input);
    fetches.push({ url, authorization: init?.headers?.Authorization ?? null });
    const list = left.get(url);
    if (!list || list.length === 0) throw new TypeError("fetch failed");
    const reply = list.length > 1 ? list.shift()! : list[0]!;
    return new Response(reply.body === undefined ? null : JSON.stringify(reply.body), { status: reply.status });
  }) as typeof fetch;
  const env = { ...process.env, KIMI_SHARE_DIR: spec.share };
  try {
    await run({
      name: spec.name,
      flavor: KIMI_ACP_FLAVOR,
      agent: { newResult: kimiModels(spec.model ?? KIMI_MODEL), prompts: spec.prompts },
      options: spec.profile
        ? { profileGeneration: true }
        : {
            readRateLimits: () =>
              readKimiUsage(true, env).pipe(Effect.mapError((failure) => providerFailure(failure.cause))),
            savedSignInCheck: kimiSavedSignInCheck(() => env),
          },
      run: async (c) => {
        await spec.run(c);
        c.results.push({ method: "kimi/fetches", ok: true, result: fetches });
      },
    });
  } finally {
    globalThis.fetch = saved;
  }
};
const kimiPrompts = { empty: { updates: [] }, hi: { updates: [chunk("Hi.")] } };
const rateLimits = (c: Ctx) => quiet(c.request("account/rateLimits/read", {}));
await kimiRun({
  name: "kimi-signin-turn",
  share: kimiShare(KIMI_PAST),
  replies: { [`${KIMI_API}/models`]: [{ status: 401 }] },
  prompts: kimiPrompts,
  run: async (c) => {
    await init(c);
    const thread = await start(c);
    await turn(c, thread, {}, "empty");
    await done(c);
    await rateLimits(c);
    await turn(c, thread, {}, "hi");
    await done(c, 2);
  },
});
const lastingShare = kimiShare(KIMI_LATER);
await kimiRun({
  name: "kimi-signin-lasting",
  share: lastingShare,
  replies: {
    [`${KIMI_API}/models`]: [{ status: 401 }],
    [`${KIMI_API}/usages`]: [{ status: 200, body: kimiUsageBody }],
  },
  prompts: kimiPrompts,
  run: async (c) => {
    await init(c);
    const thread = await start(c);
    await rateLimits(c);
    await turn(c, thread, {}, "empty");
    await done(c);
    await c.waitFor((e) => e.event === "exit");
    await new Promise((resolve) => setTimeout(resolve, 300));
    await rateLimits(c);
  },
});
await kimiRun({
  name: "kimi-signin-at-start",
  share: lastingShare,
  replies: {},
  prompts: kimiPrompts,
  run: async (c) => {
    await init(c);
    await quiet(c.request("account/read", { refreshToken: false }));
    await quiet(c.request("model/list", { includeHidden: false }));
    await rateLimits(c);
    await quiet(start(c));
  },
});
await kimiRun({
  name: "kimi-signin-kept",
  share: kimiShare(KIMI_LATER),
  replies: {
    [`${KIMI_API}/models`]: [{ status: 200, body: { data: [] } }],
    [`${KIMI_API}/usages`]: [{ status: 500 }, { status: 200, body: kimiUsageBody }],
  },
  prompts: kimiPrompts,
  run: async (c) => {
    await init(c);
    const thread = await start(c);
    await turn(c, thread, {}, "empty");
    await done(c);
    await rateLimits(c);
    await rateLimits(c);
  },
});
await kimiRun({
  name: "kimi-signin-other-model",
  share: kimiShare(KIMI_LATER),
  model: "moonshot/kimi-k2",
  replies: { [`${KIMI_API}/models`]: [{ status: 401 }] },
  prompts: kimiPrompts,
  run: async (c) => {
    await init(c);
    const thread = await start(c);
    await turn(c, thread, {}, "empty");
    await done(c);
  },
});
await kimiRun({
  name: "kimi-profile-permission",
  share: kimiShare(KIMI_LATER),
  replies: {},
  profile: true,
  prompts: {
    ask: {
      updates: [chunk("Profile.")],
      requests: [
        {
          method: "session/request_permission",
          params: {
            toolCall: {
              toolCallId: "p1",
              title: "Write file",
              kind: "edit",
              status: "pending",
              rawInput: { path: "a.txt" },
            },
            options: [
              { optionId: "allow", name: "Allow", kind: "allow_once" },
              { optionId: "deny", name: "Deny", kind: "reject_once" },
            ],
          },
        },
      ],
    },
  },
  run: async (c) => {
    await init(c);
    const thread = await start(c);
    await turn(c, thread, {}, "ask");
    await done(c);
  },
});
// ---- OpenCode account readers in the client (the driver's savedKey, providerKeyStored, providerRefusalStatus,
// savedKeyShadowed, readRateLimits) over a temp OpenCode data folder and a scripted fetch; each scenario adds the
// fetches as an "opencode/fetches" result. The Rust test builds the same folder (opencodeData below). ----
const OPENCODE_GO_USAGE = "https://opencode.ai/zen/go/v1/usage";
export interface OpenCodeData {
  credentials: [string, string, string, number, number][];
  messages: [string, number, string][];
}
const opencodeFolder = (data: OpenCodeData) => {
  const root = mkdtempSync(join(tmpdir(), "opencode-data-"));
  const folder = join(root, "opencode");
  mkdirSync(folder, { recursive: true });
  const database = new DatabaseSync(join(folder, "opencode.db"));
  database.exec(`CREATE TABLE credential (id TEXT PRIMARY KEY, integration_id TEXT, value TEXT, active INTEGER, time_created INTEGER);
    CREATE TABLE session_message (session_id TEXT, seq INTEGER, data);`);
  for (const row of data.credentials) database.prepare("INSERT INTO credential VALUES (?, ?, ?, ?, ?)").run(...row);
  for (const row of data.messages) database.prepare("INSERT INTO session_message VALUES (?, ?, ?)").run(...row);
  database.close();
  return root;
};
const authRefused = { error: { code: -32000, message: "Authentication required" } };
const opencodeRun = async (spec: {
  name: string;
  model: string;
  apiKey: string | null;
  data: OpenCodeData;
  replies: KimiReply[];
  run: (c: Ctx) => Promise<void>;
}) => {
  const root = opencodeFolder(spec.data);
  const env = { ...process.env, XDG_DATA_HOME: root };
  const left = [...spec.replies];
  const fetches: Json[] = [];
  const saved = globalThis.fetch;
  globalThis.fetch = (async (input: unknown, init?: { headers?: Record<string, string> }) => {
    const url = String(input instanceof Request ? input.url : input);
    fetches.push({ url, authorization: init?.headers?.Authorization ?? null });
    if (url !== OPENCODE_GO_USAGE || left.length === 0) throw new TypeError("fetch failed");
    const reply = left.length > 1 ? left.shift()! : left[0]!;
    return new Response(reply.body === undefined ? null : JSON.stringify(reply.body), { status: reply.status });
  }) as typeof fetch;
  try {
    await run({
      name: spec.name,
      flavor: OPENCODE_ACP_FLAVOR,
      agent: {
        newResult: {
          models: { availableModels: [{ modelId: spec.model, name: "Model" }], currentModelId: spec.model },
        },
        prompts: { fail: authRefused, hi: { updates: [chunk("Hi.")] } },
      },
      options: {
        provider: "opencode",
        savedKey: (modelId: string | null) =>
          Boolean(spec.apiKey) && (modelId?.toLowerCase().startsWith("opencode-go/") ?? false),
        providerKeyStored: (provider: string) => Effect.runSync(hasOpenCodeProviderKey(provider, env)),
        providerRefusalStatus: (sessionId: string) => Effect.runSync(readOpenCodeRefusalStatus(sessionId, env)),
        savedKeyShadowed: () => {
          const ownKey = Effect.runSync(readOpenCodeStoredKey("opencode-go", env));
          return ownKey !== null && ownKey !== spec.apiKey;
        },
        readRateLimits: () =>
          readOpenCodeGoUsage(spec.apiKey).pipe(Effect.mapError((failure) => providerFailure(failure.cause))),
      },
      run: async (c) => {
        await spec.run(c);
        c.results.push({ method: "opencode/fetches", ok: true, result: fetches });
      },
    });
  } finally {
    globalThis.fetch = saved;
    rmSync(root, { recursive: true, force: true });
  }
};
const opencodeTurns = async (c: Ctx) => {
  await init(c);
  const thread = await start(c);
  await rateLimits(c);
  await turn(c, thread, {}, "fail");
  await done(c);
  await turn(c, thread, {}, "hi");
  await done(c, 2);
  await rateLimits(c);
};
const goUsage = {
  usage: {
    rolling: { percent: 30, resetsAt: "2026-12-10T15:00:00Z" },
    weekly: { percent: 40, resetsAt: "2026-12-14T00:00:00Z" },
  },
};
export const OPENCODE_SCENARIOS: Record<
  string,
  { model: string; apiKey: string | null; data: OpenCodeData; replies: KimiReply[] }
> = {
  "opencode-go-refused": {
    model: "opencode-go/glm-5",
    apiKey: "app-key",
    data: {
      credentials: [],
      messages: [["s-2", 1, JSON.stringify({ error: { type: "provider.auth", status: 403 } })]],
    },
    replies: [{ status: 200, body: goUsage }, { status: 500 }],
  },
  "opencode-own-key": {
    model: "opencode-go/glm-5",
    apiKey: "app-key",
    data: { credentials: [["1", "opencode-go", JSON.stringify({ type: "key", key: "own-key" }), 1, 1]], messages: [] },
    replies: [{ status: 401 }],
  },
  "opencode-provider-key": {
    model: "anthropic/claude-sonnet",
    apiKey: null,
    data: { credentials: [["1", "anthropic", "{}", 1, 1]], messages: [] },
    replies: [],
  },
  "opencode-no-provider-key": {
    model: "openrouter/some-model",
    apiKey: "app-key",
    data: { credentials: [], messages: [] },
    replies: [{ status: 403 }],
  },
};
// ---- OpenCode on the facade: background shells (unsentBackgroundTurns) and child sessions (childSessionUpdates) ----
await run({
  name: "opencode-background-shell",
  script: backgroundAgent,
  flavor: OPENCODE_ACP_FLAVOR,
  agent: {
    prompts: { "start server": { updates: shellTurn } },
    updatedAt: ["u1", "u2"],
    loads: [{ updates: shellTurn }, { updates: [...shellTurn, chunk("Server is up.", "m2")] }],
  },
  run: async (c) => {
    await init(c);
    const thread = await start(c);
    await turn(c, thread, {}, "start server");
    await done(c, 1);
    await c.waitFor(() => c.events.filter(completed).length >= 2, 40_000);
  },
});
const childUpdate = (childSessionId: string, fields: Json) => ({
  method: "_opencode/session/child_update",
  params: {
    rootSessionId: "$session",
    parentSessionId: "$session",
    childSessionId,
    depth: 1,
    title: "Explore",
    ...fields,
  },
});
const launch = (id: string, input: Json) => ({
  sessionUpdate: "tool_call",
  toolCallId: id,
  title: "task",
  kind: "other",
  status: "in_progress",
  rawInput: input,
});
await run({
  name: "opencode-child-sessions",
  flavor: OPENCODE_ACP_FLAVOR,
  agent: {
    prompts: {
      delegate: {
        updates: [launch("t1", { description: "Explore", prompt: "Find the tests", subagent_type: "explore" })],
        notifications: [
          childUpdate("c1", { type: "status", status: "created" }),
          childUpdate("c1", {
            type: "update",
            update: {
              sessionUpdate: "tool_call",
              toolCallId: "ct1",
              title: "read",
              kind: "read",
              status: "in_progress",
              rawInput: { filePath: "src/a.ts" },
            },
          }),
          childUpdate("c1", {
            type: "update",
            update: {
              sessionUpdate: "agent_message_chunk",
              messageId: "cm1",
              content: { type: "text", text: "Found two." },
            },
          }),
          childUpdate("c2", {
            depth: 2,
            parentSessionId: "c1",
            type: "update",
            update: {
              sessionUpdate: "agent_message_chunk",
              messageId: "cm2",
              content: { type: "text", text: "Nested." },
            },
          }),
          childUpdate("c1", { type: "status", status: "completed" }),
        ],
        after: [
          { sessionUpdate: "tool_call_update", toolCallId: "t1", status: "completed", rawOutput: { output: "done" } },
          chunk("Delegated.", "m1"),
        ],
      },
      failing: {
        updates: [launch("t2", { description: "Build", prompt: "Run the build", background: true })],
        notifications: [
          childUpdate("c3", { title: "Build", type: "status", status: "running" }),
          childUpdate("c3", { title: "Build", type: "status", status: "failed", error: { message: "make failed" } }),
          childUpdate("c9", { title: "Unknown", type: "status", status: "completed" }),
        ],
        after: [chunk("Build failed.", "m2")],
      },
    },
  },
  run: async (c) => {
    await init(c);
    const thread = await start(c);
    await turn(c, thread, {}, "delegate");
    await done(c, 1);
    await turn(c, thread, {}, "failing");
    await done(c, 2);
  },
});
writeFileSync(join(fixtures, "opencode-session.cases.json"), `${JSON.stringify(OPENCODE_SCENARIOS, null, 1)}\n`);
for (const [name, scenario] of Object.entries(OPENCODE_SCENARIOS))
  await opencodeRun({ name, ...scenario, run: opencodeTurns });
process.exit(0);
