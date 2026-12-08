// Records wire traces, facade events and request results of the TypeScript AcpAgentClient for the
// session-level behaviors the Rust facade ports: model discovery, resume/load, history, MCP servers,
// steering by prompt, stall handling. Output: tests/fixtures/ts-session-<name>.jsonl and .json.
// Run: bun crates/providers/tests/ts/record-acp-session.ts
import { copyFileSync, mkdirSync, mkdtempSync, rmSync, writeFileSync, readFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { AcpAgentClient } from "../../../../src/backend/acp-client";
import { DEVIN_ACP_FLAVOR, customAgentFlavor } from "../../../../src/backend/acp-flavor";
import { runCauseEffect } from "../../../../src/backend/effect-boundary";
import { installFakeAgent } from "../../../../scripts/provider-fakes/host";

const here = import.meta.dirname;
const fixtures = resolve(here, "../fixtures");
const tee = join(here, "tee-cli.cjs");
type Json = Record<string, unknown>;

interface Ctx {
  workspace: string;
  events: Json[];
  results: Json[];
  request: (method: string, params: unknown) => Promise<unknown>;
  waitFor: (test: (event: Json) => boolean) => Promise<Json>;
  client: AcpAgentClient;
}
interface Spec {
  name: string;
  agent?: Json;
  fake?: string; // a provider-fakes agent instead of the scripted one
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
    copyFileSync(join(here, "session-acp-agent.cjs"), script);
    command = [process.execPath, script];
    env.AGENT_CONFIG = config;
  }
  env.TEE_COMMAND = JSON.stringify(command);
  const client = new AcpAgentClient({ executable: tee, version: "", source: "system" }, 20_000, {
    provider: "acp",
    flavor: spec.command === "devin" ? DEVIN_ACP_FLAVOR : customAgentFlavor(spec.command ?? "fake"),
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
  client.on("request", (r) => push({ event: "request", method: r.method, params: r.params }));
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
    waitFor: async (test) => {
      const deadline = Date.now() + 15_000;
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
  const norm = (text: string) => text.replaceAll(workspace, "/w").replaceAll(process.execPath, "/BIN").replace(/devin-\d+-/g, "devin-0-").replace(/Bearer [A-Za-z0-9_-]{20,}/g, "Bearer <token>").replace(/127\.0\.0\.1:\d+/g, "127.0.0.1:0");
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
const only = process.argv[2];
const run = (spec: Spec) => (only && only !== spec.name ? Promise.resolve() : scenario(spec));
const init = (c: Ctx) => c.request("initialize", { clientInfo: { name: "codebot", title: "CodeBot", version: "0.1.0" } });
const completed = (event: Json) => event.event === "notification" && event.method === "turn/completed";

const effortOption = (current: string, values: string[]) => ({ id: "effort", name: "Effort", type: "select", category: "thought_level", currentValue: current, options: values.map((v) => ({ value: v, name: v })) });
const modelOption = (current: string) => ({ id: "model", name: "Model", type: "select", category: "model", currentValue: current, options: [{ value: "m-a", name: "Model A" }, { value: "m-b", name: "Model B" }, { value: "m-c", name: "Model C" }] });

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
          { modelId: "x/one", name: "One", description: "First", _meta: { reasoningEfforts: [{ value: "low" }, { value: "high" }], reasoningEffort: "high" } },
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
    newResult: { models: { availableModels: [{ modelId: "m1", name: "M1" }], currentModelId: "m1" }, configOptions: [effortOption("medium", ["low", "medium"])] },
    loadResult: { models: { availableModels: [{ modelId: "m1", name: "M1" }], currentModelId: "m1" } },
  },
  run: async (c) => {
    await init(c);
    await c.request("thread/start", { cwd: c.workspace, runtimeWorkspaceRoots: [c.workspace] });
    await c.request("thread/resume", { threadId: resumeId, cwd: c.workspace, runtimeWorkspaceRoots: [c.workspace] }).catch(() => undefined);
  },
});
await run(resumeScenario("resume-load", { loadSession: true }, [], "old-1"));
await run(resumeScenario("resume-resume", { loadSession: true, sessionCapabilities: { resume: {}, close: {} } }, [], "old-1"));
await run(resumeScenario("resume-missing", { loadSession: true }, ["gone-1"], "gone-1"));
await run(resumeScenario("resume-unsupported", {}, [], "old-1"));

const text = (kind: string, value: string, messageId?: string) => ({ sessionUpdate: kind, content: { type: "text", text: value }, ...(messageId ? { messageId } : {}) });
await run({
  name: "history",
  agent: {
    capabilities: { loadSession: true },
    history: [
      text("user_message_chunk", "first q", "u1"),
      text("agent_thought_chunk", "hmm"),
      text("agent_message_chunk", "first ", "a1"),
      text("agent_message_chunk", "answer", "a1"),
      { sessionUpdate: "tool_call", toolCallId: "t1", title: "ls", kind: "execute", status: "in_progress", rawInput: { cmd: "ls" } },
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
  name: "history-missing",
  agent: { capabilities: { loadSession: true }, missing: ["gone-1"] },
  run: async (c) => {
    await init(c);
    await c.request("thread/read", { threadId: "gone-1", includeTurns: true, cwd: c.workspace }).catch(() => undefined);
  },
});

const npath = process.execPath;
const mcpConfig = (name: string, extra: Json) => ({ id: `id-${name}`, name, transport: "stdio", command: npath, args: ["--flag"], workingDirectory: "", env: [{ key: "PATH", value: "/usr/bin:/bin" }, { key: "A", value: "1" }], envPassthrough: [], headers: [], url: "", enabled: true, ...extra });
await run({
  name: "mcp",
  agent: { newResult: {}, loadResult: {} },
  options: {
    mcpServers: () => [mcpConfig("alpha", {}), mcpConfig("web server", { transport: "http", url: "https://x.example/mcp", command: "", args: [], headers: [{ key: "X-K", value: "v" }] }), mcpConfig("nope", { command: "/nonexistent/cmd" })],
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
  agent: { prompts: { quiet: { updates: [text("agent_message_chunk", "partial")], silent: true }, "tool-quiet": { updates: [{ sessionUpdate: "tool_call", toolCallId: "t1", title: "x", kind: "execute", status: "in_progress" }], silent: true } } },
  options: { turnStallMs: 400 },
  run: async (c) => {
    await init(c);
    const started = (await c.request("thread/start", { cwd: c.workspace, runtimeWorkspaceRoots: [c.workspace] })) as { thread: { id: string } };
    await c.request("turn/start", { threadId: started.thread.id, input: [{ type: "text", text: "quiet", text_elements: [] }] });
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
    const started = (await c.request("thread/start", { cwd: c.workspace, runtimeWorkspaceRoots: [c.workspace] })) as { thread: { id: string } };
    const turn = (await c.request("turn/start", { threadId: started.thread.id, input: [{ type: "text", text: "work", text_elements: [] }] })) as { turn: { id: string } };
    await c.waitFor((e) => e.event === "notification" && e.method === "item/started");
    await c.request("turn/steer", { threadId: started.thread.id, expectedTurnId: turn.turn.id, input: [{ type: "text", text: "go left", text_elements: [] }] });
    await c.waitFor(completed);
    await c.request("turn/steer", { threadId: started.thread.id, expectedTurnId: turn.turn.id, input: [{ type: "text", text: "late", text_elements: [] }] }).catch(() => undefined);
  },
});
process.exit(0);
