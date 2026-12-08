// Records the facade events the TypeScript ACP client emits for scripted session/update streams
// (custom agent flavors) into tests/fixtures/acp-updates.cases.json, for acp_updates.rs.
// Run: bun crates/providers/tests/ts/record-acp-updates.ts
import { copyFileSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { runCauseEffect } from "../../../../src/backend/effect-boundary";
import { requireProviderDriver } from "../../../../src/backend/provider-drivers";
import { CustomAgentStore } from "../../../../src/main/custom-agent-store";
import { xorCipher } from "../../../../scripts/provider-fakes/host";

const here = import.meta.dirname;
type Json = Record<string, unknown>;
const text = (value: string, messageId?: string) => ({ sessionUpdate: "agent_message_chunk", content: { type: "text", text: value }, ...(messageId ? { messageId } : {}) });
const thought = (value: string) => ({ sessionUpdate: "agent_thought_chunk", content: { type: "text", text: value } });
const tool = (id: string, extra: Json = {}) => ({ sessionUpdate: "tool_call", toolCallId: id, title: `run ${id}`, kind: "execute", status: "in_progress", ...extra });
const toolUpdate = (id: string, extra: Json = {}) => ({ sessionUpdate: "tool_call_update", toolCallId: id, ...extra });
const ok = { stopReason: "end_turn", usage: { inputTokens: 10, outputTokens: 2, totalTokens: 12 } };

interface Scenario { name: string; command: string; updates: Json[]; result?: Json; error?: Json; answers?: Record<string, unknown>; cwd?: boolean }
const scenarios: Scenario[] = [
  { name: "plain text", command: "fake", updates: [text("Hello "), text("world")] },
  { name: "empty answer", command: "fake", updates: [] },
  { name: "empty answer omp", command: "omp", updates: [] },
  { name: "thought then answer", command: "fake", updates: [thought("thinking "), thought("more"), text("done")] },
  { name: "answer then thought then answer", command: "fake", updates: [text("first"), thought("hm"), text("second")] },
  { name: "tool lifecycle", command: "fake", updates: [tool("t1", { rawInput: { cmd: "ls" }, locations: [{ path: "/w/a.txt" }] }), toolUpdate("t1", { status: "completed", rawOutput: "a.txt" }), text("listed")] },
  { name: "tool failed with content", command: "fake", updates: [tool("t1", { rawInput: { cmd: "x" } }), toolUpdate("t1", { status: "failed", content: [{ type: "content", content: { type: "text", text: "boom" } }] }), text("sorry")] },
  { name: "tool update without call", command: "fake", updates: [toolUpdate("t9", { status: "in_progress", title: "late", kind: "read" }), toolUpdate("t9", { status: "completed", rawOutput: { ok: true } })] },
  { name: "tool with diff", command: "fake", updates: [tool("t2", { kind: "edit", content: [{ type: "diff", path: "/w/a.txt", oldText: "a", newText: "b" }] }), toolUpdate("t2", { status: "completed" })] },
  { name: "tool left running", command: "fake", updates: [tool("t3"), text("later")] },
  { name: "two tools interleaved", command: "fake", updates: [tool("a"), tool("b", { kind: "read" }), toolUpdate("b", { status: "completed", rawOutput: "B" }), toolUpdate("a", { status: "completed", rawOutput: "A" }), text("end")] },
  { name: "message before tool becomes commentary", command: "fake", updates: [text("let me look"), tool("t1"), toolUpdate("t1", { status: "completed", rawOutput: 1 }), text("found it")] },
  { name: "plan update", command: "fake", updates: [{ sessionUpdate: "plan", entries: [{ content: "one", priority: "high", status: "completed" }, { content: "two", priority: "low", status: "in_progress" }, { content: "three", priority: "low", status: "pending" }, { bogus: 1 }] }, text("go")] },
  { name: "plan only", command: "omp", updates: [{ sessionUpdate: "plan", entries: [{ content: "x", priority: "high", status: "pending" }] }] },
  { name: "usage update", command: "fake", updates: [{ sessionUpdate: "usage_update", used: 500, size: 8000, cost: { amount: 0.25, currency: "USD" } }, text("hi")] },
  { name: "usage update invalid", command: "fake", updates: [{ sessionUpdate: "usage_update", used: -1, size: 0 }, text("hi")] },
  { name: "config option update", command: "fake", updates: [{ sessionUpdate: "config_option_update", configOptions: [{ id: "verbose", name: "Verbose", type: "boolean", currentValue: true }] }, text("hi")] },
  { name: "state updates ignored", command: "fake", updates: [{ sessionUpdate: "current_mode_update", currentModeId: "x" }, { sessionUpdate: "session_info_update", title: "t" }, { sessionUpdate: "user_message_chunk", content: { type: "text", text: "echo" } }, text("hi")] },
  { name: "available commands", command: "fake", updates: [{ sessionUpdate: "available_commands_update", availableCommands: [{ name: "/review", description: "Review", input: { hint: "<f>" } }] }, text("hi")] },
  { name: "message per id kimi", command: "kimi", updates: [text("one", "m1"), text("two", "m2"), text("more", "m2")] },
  { name: "message per id kimi text with newline", command: "kimi", updates: [text("one\n", "m1"), text("two", "m2"), text("x\n\n", "m3"), text("y", "m4")] },
  { name: "hermes resends answer", command: "hermes", updates: [text("a", "m1"), text("b", "m1"), text("c", "m1"), text("abc", "m1")] },
  { name: "hermes no resend", command: "hermes", updates: [text("a", "m1"), text("b", "m1"), text("c")] },
  { name: "stop reason cancelled", command: "fake", updates: [text("part")], result: { stopReason: "cancelled" } },
  { name: "stop reason refusal", command: "fake", updates: [text("part")], result: { stopReason: "refusal" } },
  { name: "stop reason refusal omp", command: "omp", updates: [], result: { stopReason: "refusal" } },
  { name: "stop reason max tokens", command: "fake", updates: [text("part")], result: { stopReason: "max_tokens" } },
  { name: "request error", command: "fake", updates: [text("part")], error: { code: -32603, message: "Internal error", data: { details: "bad thing" } } },
  { name: "request error with tool running", command: "fake", updates: [tool("t1"), text("part")], error: { code: -32603, message: "kaput" } },
  { name: "request error hermes admitted", command: "hermes", updates: [text("Oops\n\nProvider said: rate limited")], error: { code: -32603, message: "x", data: { details: "admitted_turn_failed", failure_reason: "rate_limit" } } },
  { name: "request error hermes gateway", command: "hermes", updates: [], error: { code: -32603, message: "x", data: { details: "Gateway disconnected (1)" } } },
  { name: "no usage", command: "fake", updates: [text("x")], result: { stopReason: "end_turn" } },
  { name: "whitespace answer", command: "fake", updates: [text("   ")] },
  { name: "tool then empty", command: "fake", updates: [tool("t1"), toolUpdate("t1", { status: "completed", rawOutput: "x" })] },
  { name: "thought only", command: "fake", updates: [thought("pondering")] },
  { name: "tool pending then in progress", command: "fake", updates: [tool("p", { status: "pending" }), toolUpdate("p", { status: "in_progress", rawInput: { a: 1 } }), toolUpdate("p", { status: "completed", rawOutput: "done" })] },
  { name: "usage drop compaction", command: "fake", updates: [{ sessionUpdate: "usage_update", used: 1000, size: 8000 }, { sessionUpdate: "usage_update", used: 100, size: 8000 }, text("after")] },
  { name: "compaction update", command: "fake", updates: [{ sessionUpdate: "compaction_update", compactionId: "c1", status: "completed" }] },
  { name: "compaction update pending", command: "fake", updates: [{ sessionUpdate: "compaction_update", compactionId: "c1", status: "started" }, text("x")] },
  { name: "empty answer kimi", command: "kimi", updates: [] },
  { name: "kimi compaction no error", command: "kimi", updates: [{ sessionUpdate: "compaction_update", compactionId: "c1", status: "completed" }] },
  { name: "error auth code", command: "fake", updates: [], error: { code: -32000, message: "Authentication required" } },
  { name: "error invalid params", command: "fake", updates: [text("a")], error: { code: -32602, message: "Invalid params" } },
  { name: "error http status", command: "fake", updates: [], error: { code: -32603, message: "Internal error", data: { status: 429 } } },
  { name: "error data string", command: "fake", updates: [], error: { code: -32603, message: "Internal error", data: "upstream connect error" } },
  { name: "error rate limit text", command: "fake", updates: [], error: { code: -32603, message: "Rate limit reached, slow down" } },
  { name: "error not found code", command: "fake", updates: [], error: { code: -32002, message: "Resource not found" } },
  { name: "error unknown code", command: "fake", updates: [], error: { code: -32099, message: "weird" } },
  { name: "error hermes classify answer", command: "hermes", updates: [text("Oops\n\nProvider said: too many requests")], error: { code: -32603, message: "x", data: { details: "admitted_turn_failed" } } },
  { name: "stop reason max turn requests", command: "fake", updates: [text("a")], result: { stopReason: "max_turn_requests" } },
  { name: "kimi task tool", command: "kimi", updates: [tool("1:abc", { rawInput: { run_in_background: true } }), toolUpdate("1:abc", { status: "completed", rawOutput: "started" })] },
];

const ask = (name: string, method: string, params: Json) => ({ $ask: { name, method, params: { sessionId: "$session", ...params } } });
const options = [{ optionId: "allow_once", name: "Allow", kind: "allow_once" }, { optionId: "allow_always", name: "Always", kind: "allow_always" }, { optionId: "reject_once", name: "Reject", kind: "reject_once" }];
const allowOnly = [{ optionId: "ao", name: "Allow", kind: "allow_once" }];
const rejectOnly = [{ optionId: "ro", name: "Reject", kind: "reject_always" }];
const accept = { decision: "accept" };
const decline = { decision: "decline" };
const permScenarios: Scenario[] = [
  { name: "perm execute accept", command: "fake", updates: [ask("p", "session/request_permission", { toolCall: { toolCallId: "t1", title: "rm -rf build", kind: "execute", status: "pending", rawInput: "rm -rf build" }, options })], answers: { "item/commandExecution/requestApproval": accept } },
  { name: "perm execute json input decline", command: "fake", updates: [ask("p", "session/request_permission", { toolCall: { toolCallId: "t1", title: "run", kind: "execute", rawInput: { cmd: ["ls", "-la"] } }, options })], answers: { "item/commandExecution/requestApproval": decline } },
  { name: "perm approved decision", command: "fake", updates: [ask("p", "session/request_permission", { toolCall: { toolCallId: "t1", kind: "execute" }, options })], answers: { "item/commandExecution/requestApproval": { decision: "approved" } } },
  { name: "perm edit one path", command: "fake", updates: [ask("p", "session/request_permission", { toolCall: { toolCallId: "t2", title: "Edit a.txt", kind: "edit", locations: [{ path: "a.txt" }, { path: "./a.txt" }], content: [{ type: "diff", path: "a.txt", oldText: "a", newText: "b" }] }, options })], answers: { "item/fileChange/requestApproval": accept }  },
  { name: "perm edit two paths", command: "fake", updates: [ask("p", "session/request_permission", { toolCall: { toolCallId: "t2", title: "Edit", kind: "edit", locations: [{ path: "a.txt" }, { path: "sub/../b.txt" }] }, options })], answers: { "item/fileChange/requestApproval": accept }  },
  { name: "perm delete no paths", command: "fake", updates: [ask("p", "session/request_permission", { toolCall: { toolCallId: "t2", title: "Delete", kind: "delete" }, options })], answers: { "item/fileChange/requestApproval": decline } },
  { name: "perm move", command: "fake", updates: [ask("p", "session/request_permission", { toolCall: { toolCallId: "t2", title: "Move", kind: "move", locations: [{ path: "/x/y" }] }, options })], answers: { "item/fileChange/requestApproval": accept } },
  { name: "perm other kind permissions object", command: "fake", updates: [ask("p", "session/request_permission", { toolCall: { toolCallId: "t3", title: "Read secrets", kind: "read" }, options })], answers: { "item/permissions/requestApproval": { permissions: { read: true } } } },
  { name: "perm other kind empty permissions", command: "fake", updates: [ask("p", "session/request_permission", { toolCall: { toolCallId: "t3", title: "Read secrets" }, options })], answers: { "item/permissions/requestApproval": { permissions: {} } } },
  { name: "perm only allow option declined", command: "fake", updates: [ask("p", "session/request_permission", { toolCall: { toolCallId: "t3", kind: "execute" }, options: allowOnly })], answers: { "item/commandExecution/requestApproval": decline } },
  { name: "perm only reject option accepted", command: "fake", updates: [ask("p", "session/request_permission", { toolCall: { toolCallId: "t3", kind: "execute" }, options: rejectOnly })], answers: { "item/commandExecution/requestApproval": accept } },
  { name: "perm no options", command: "fake", updates: [ask("p", "session/request_permission", { toolCall: { toolCallId: "t3", kind: "execute" }, options: [] })], answers: { "item/commandExecution/requestApproval": accept } },
  { name: "perm allow always preferred when no once", command: "fake", updates: [ask("p", "session/request_permission", { toolCall: { toolCallId: "t3", kind: "execute" }, options: [{ optionId: "aa", name: "Always", kind: "allow_always" }, { optionId: "rr", name: "Never", kind: "reject_always" }] })], answers: { "item/commandExecution/requestApproval": accept } },
  { name: "perm fills from earlier tool call", command: "fake", updates: [tool("t5", { title: "npm test", kind: "execute", rawInput: { command: "npm test" }, locations: [{ path: "/w/x" }] }), ask("p", "session/request_permission", { toolCall: { toolCallId: "t5" }, options })], answers: { "item/commandExecution/requestApproval": accept } },
  { name: "perm fills edit from earlier tool call", command: "fake", updates: [tool("t6", { title: "Edit z", kind: "edit", locations: [{ path: "/w/z.txt" }] }), ask("p", "session/request_permission", { toolCall: { toolCallId: "t6" }, options })], answers: { "item/fileChange/requestApproval": accept } },
  { name: "perm answer without decision", command: "fake", updates: [ask("p", "session/request_permission", { toolCall: { toolCallId: "t7", kind: "execute" }, options })], answers: { "item/commandExecution/requestApproval": {} } },
];
const elicit = (name: string, message: string, properties: Json, required: string[] = []) => ask(name, "elicitation/create", { mode: "form", message, requestedSchema: { type: "object", properties, required } });
const elicitScenarios: Scenario[] = [
  { name: "elicit plain string", command: "fake", updates: [elicit("e", "Need a name", { name: { type: "string", title: "Name", description: "Your name" } })], answers: { "item/tool/requestUserInput": { answers: { name: { answers: ["Ada"] } } } } },
  { name: "elicit boolean and number", command: "fake", updates: [elicit("e", "Settings", { sure: { type: "boolean", title: "Sure?" }, count: { type: "integer", title: "Count" }, ratio: { type: "number" } })], answers: { "item/tool/requestUserInput": { answers: { sure: { answers: ["yes"] }, count: { answers: ["12"] }, ratio: { answers: ["x"] } } } } },
  { name: "elicit enum and oneOf", command: "fake", updates: [elicit("e", "Pick", { color: { type: "string", enum: ["red", "green"] }, size: { type: "string", oneOf: [{ const: "s", title: "Small", description: "tiny" }, { const: "l", title: "Large" }] }, tags: { type: "array", items: { type: "string", enum: ["a", "b", "c"] } } })], answers: { "item/tool/requestUserInput": { answers: { color: { answers: ["green"] }, size: { answers: ["Large"] }, tags: { answers: ["a", "b"] } } } } },
  { name: "elicit secret and custom field", command: "fake", updates: [elicit("e", "Login", { api_key: { type: "string", title: "API key" }, mode: { type: "string", enum: ["a", "b"] }, mode_custom: { type: "string" }, other_custom: { type: "string" } }, ["api_key"])], answers: { "item/tool/requestUserInput": { answers: { api_key: { answers: ["k"] }, mode: { answers: ["a"] } } } } },
  { name: "elicit no fields", command: "fake", updates: [elicit("e", "Continue?", {})], answers: { "item/tool/requestUserInput": { answers: { response: { answers: ["ok"] } } } } },
  { name: "elicit declined without answers", command: "fake", updates: [elicit("e", "Continue?", { x: { type: "string" } })], answers: { "item/tool/requestUserInput": {} } },
  { name: "elicit empty answers", command: "fake", updates: [elicit("e", "Continue?", { x: { type: "string" } })], answers: { "item/tool/requestUserInput": { answers: { x: { answers: [] } } } } },
  { name: "elicit many options", command: "fake", updates: [elicit("e", "Pick", { pick: { type: "string", enum: ["a", "b", "c", "d", "e", "f", "g"], description: "Choose one", title: "T".repeat(130) } })], answers: { "item/tool/requestUserInput": { answers: { pick: { answers: ["g"] } } } } },
  { name: "elicit long labels", command: "fake", updates: [elicit("e", "m".repeat(2100), { pick: { type: "string", enum: ["L".repeat(130), "short"] } })], answers: { "item/tool/requestUserInput": { answers: { pick: { answers: ["L".repeat(120)] } } } } },
  { name: "elicit boolean yes no", command: "fake", updates: [elicit("e", "ok?", { go: { type: "boolean" } })], answers: { "item/tool/requestUserInput": { answers: { go: { answers: ["No"] } } } } },
];
scenarios.push(...permScenarios, ...elicitScenarios);

const dir = mkdtempSync(join(tmpdir(), "rec-acp-updates-"));
const scriptPath = join(dir, "scenarios.json");
writeFileSync(scriptPath, JSON.stringify(Object.fromEntries(scenarios.map((s) => [s.name, { updates: s.updates, result: s.result ?? ok, error: s.error }]))));
let currentAnswers: Record<string, unknown> = {};
const commands = new Map<string, string>();
for (const s of scenarios) {
  if (commands.has(s.command)) continue;
  const sub = join(dir, s.command);
  mkdirSync(sub);
  const path = join(sub, s.command);
  copyFileSync(join(here, "scripted-acp-agent.cjs"), path);
  commands.set(s.command, path);
}

const cases: Json[] = [];
for (const command of commands.keys()) {
  const workspace = join(dir, `ws-${command}`);
  mkdirSync(workspace);
  const store = new CustomAgentStore({ path: join(dir, `agents-${command}.json`), cipher: xorCipher });
  await runCauseEffect(store.load());
  await runCauseEffect(store.save({ id: "fake", name: "fake", command: commands.get(command)!, args: [], env: [{ name: "SCENARIOS", value: scriptPath }], usagePrompt: null }));
  const driver = requireProviderDriver("acp");
  const context = { apiKey: () => null, customProviders: () => [], mcpServers: () => [], customAgents: () => store.configs() };
  const cli = await runCauseEffect(driver.resolveCli());
  const client = driver.createClient(cli, 20_000, context, undefined);
  const events: Json[] = [];
  const waiters: Array<() => void> = [];
  const push = (event: Json) => { events.push(event); for (const w of waiters.splice(0)) w(); };
  client.on("notification", (n) => push({ event: "notification", method: n.method, params: n.params }));
  client.on("request", (r) => { push({ event: "request", method: r.method, params: r.params }); client.respond(r.id, currentAnswers[r.method] ?? {}); });
  client.on("diagnostic", (message) => push({ event: "diagnostic", message }));
  const request = (method: string, params: unknown) => runCauseEffect(client.request(method, params, (v) => v));
  client.start();
  await request("initialize", { clientInfo: { name: "codebot", title: "CodeBot", version: "0.1.0" } });
  await request("account/read", { refreshToken: false });
  await request("model/list", { includeHidden: false });
  for (const s of scenarios.filter((x) => x.command === command)) {
    const started = (await request("thread/start", { model: "fake/default", cwd: workspace, runtimeWorkspaceRoots: [workspace] })) as { thread: { id: string } };
    const threadId = started.thread.id;
    events.length = 0;
    currentAnswers = s.answers ?? {};
    const turn = (await request("turn/start", { threadId, model: "fake/default", input: [{ type: "text", text: s.name, text_elements: [] }] })) as { turn?: { id?: string } };
    const deadline = Date.now() + 15_000;
    while (!events.some((e) => e.event === "notification" && e.method === "turn/completed")) {
      if (Date.now() > deadline) throw new Error(`${s.name}: timed out`);
      await new Promise<void>((done) => { waiters.push(done); setTimeout(done, 100); });
    }
    await new Promise((done) => setTimeout(done, 50));
    const turnId = String(turn.turn?.id ?? "");
    const norm = (value: unknown) => JSON.parse(JSON.stringify(value).replaceAll(turnId, "<turn>").replaceAll(threadId, "<thread>").replaceAll(workspace, "/w").replace(/"promptId":"[^"]*"/g, '"promptId":"<id>"'));
    cases.push({ name: s.name, command: s.command, label: "fake", cwd: workspace.replaceAll(workspace, "/w"), answers: s.answers ?? null, updates: s.updates, result: s.result ?? ok, error: s.error ?? null, events: norm(events) });
    console.log(s.name, "->", events.map((e) => e.method ?? e.event).join(" "));
  }
  await runCauseEffect(client.stop()).catch(() => undefined);
}
rmSync(dir, { recursive: true, force: true });
writeFileSync(resolve(here, "../fixtures/acp-updates.cases.json"), `${JSON.stringify(cases, null, 1)}\n`);
