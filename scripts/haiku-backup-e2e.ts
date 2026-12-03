import assert from "node:assert/strict";
import { randomUUID } from "node:crypto";
import { EventEmitter } from "node:events";
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { AGENT_PROVIDERS, type AgentBackupModels, MODEL_SWITCH_ITEM_TYPES } from "@codebot/contracts/ipc";
import { isDynamicRecord } from "@codebot/contracts/runtime-values";
import { sourceText } from "@codebot/i18n/source";
import { Effect } from "effect";
import type { AgentBrowserHost } from "../src/backend/agent/turn-lifecycle";
import type { AgentClient, DiagnosticOrigin } from "../src/backend/agent-client";
import type { ClaudeCliInfo } from "../src/backend/cli";
import type { AppServerNotification, AppServerRequest, RequestId, ResponseDecoder } from "../src/backend/protocol";
import { providerSync } from "../src/backend/provider-client-effects";
import type { ReadProviderHistory } from "../src/backend/provider-history";

const OUT = resolve(import.meta.dirname, "../.codebot-build/haiku-backup-e2e");
const OPUS = "claude-opus-5-5";
const SONNET = "claude-sonnet-5-5";
const HAIKU = "claude-haiku-5-5";
const root = await mkdtemp(join(tmpdir(), "codebot-haiku-backup-"));
const userData = join(root, "user-data");
const home = join(root, "home");
const turnLog = join(root, "turns.jsonl");
const stateFile = join(root, "state.json");
const claudeExecutable = join(root, "claude");

process.env.HOME = home;
process.env.CODEBOT_CLAUDE_PATH = claudeExecutable;
process.env.CLAUDE_CONFIG_DIR = join(home, ".claude");
mkdirSync(home, { recursive: true });

const { AgentService } = await import("../src/backend/agent-service");
const { AgentStore } = await import("../src/backend/agent-store");
const { ClaudeAgentClient } = await import("../src/backend/claude-client");
const { runCauseEffect } = await import("../src/backend/effect-boundary");
const { MailboxStore } = await import("../src/backend/mailbox-store");
const { CodeBotDatabase } = await import("../src/backend/codebot-database");

const STAND_IN_CLAUDE = `#!${process.execPath}
const fs = require("node:fs");
const { randomUUID } = require("node:crypto");
const args = process.argv.slice(2);
if (args.includes("--version")) {
  process.stdout.write("2.1.302 (Claude Code)\\n");
  process.exit(0);
}
const option = (name) => {
  const index = args.findIndex((arg) => arg === name || arg.startsWith(name + "="));
  if (index < 0) return null;
  return args[index] === name ? (args[index + 1] ?? null) : args[index].slice(name.length + 1);
};
const sessionId = option("--resume") ?? option("--session-id") ?? randomUUID();
let model = option("--model");
const write = (message) => process.stdout.write(JSON.stringify(message) + "\\n");
const result = (fields) =>
  write({ type: "result", subtype: "success", session_id: sessionId, uuid: randomUUID(), duration_ms: 1,
    duration_api_ms: 1, num_turns: 1, total_cost_usd: 0, usage: { input_tokens: 0, output_tokens: 0 },
    permission_denials: [], modelUsage: {}, ...fields });
const assistant = (text) =>
  write({ type: "assistant", message: { id: "msg_" + randomUUID(), type: "message", role: "assistant", model,
    content: [{ type: "text", text }], stop_reason: null, usage: { input_tokens: 1, output_tokens: 1 } },
    parent_tool_use_id: null, session_id: sessionId, uuid: randomUUID() });
const readState = () => JSON.parse(fs.readFileSync(${JSON.stringify(stateFile)}, "utf8"));
const turn = (message) => {
  const state = readState();
  const input = JSON.stringify(message);
  fs.appendFileSync(${JSON.stringify(turnLog)}, JSON.stringify({ model, input }) + "\\n");
  if (state.limited.includes(model)) {
    return result({ is_error: true, result: "You've hit your limit. Try again later." });
  }
  const finish = () => {
    assistant("Done.");
    result({ is_error: false, result: "Done." });
  };
  if (input.includes("hold-turn")) setTimeout(finish, 1_500);
  else finish();
};
const taken = new Set();
const lifecycle = (uuid, state) =>
  write({ type: "command_lifecycle", command_uuid: uuid, state, uuid: randomUUID(), session_id: sessionId });
let buffer = "";
process.stdin.setEncoding("utf8");
process.stdin.on("data", (chunk) => {
  buffer += chunk;
  let newline = buffer.indexOf("\\n");
  while (newline >= 0) {
    const line = buffer.slice(0, newline).trim();
    buffer = buffer.slice(newline + 1);
    newline = buffer.indexOf("\\n");
    if (!line) continue;
    const message = JSON.parse(line);
    if (message.type === "control_request") {
      if (message.request?.subtype === "set_model") model = message.request.model ?? model;
      write({ type: "control_response", response: { subtype: "success", request_id: message.request_id, response: {} } });
    } else if (message.type === "user" && !taken.has(message.uuid)) {
      taken.add(message.uuid);
      lifecycle(message.uuid, "started");
      turn(message);
      lifecycle(message.uuid, "completed");
    }
  }
});
process.stdin.on("end", () => process.exit(0));
`;

interface ClientEvents {
  notification: [notification: AppServerNotification];
  request: [request: AppServerRequest];
  exit: [error: Error];
  diagnostic: [message: string, origin?: DiagnosticOrigin];
}

const EFFORTS = {
  defaultReasoningEffort: "medium",
  supportedReasoningEfforts: [{ reasoningEffort: "medium" }, { reasoningEffort: "low" }],
};
const listed = [HAIKU, SONNET, OPUS];

class ClaudeStandIn extends EventEmitter<ClientEvents> implements AgentClient {
  readonly provider = "claude";
  readonly contextCompaction = "native";
  readonly #real: InstanceType<typeof ClaudeAgentClient>;
  readonly readHistory: ReadProviderHistory;
  readonly toolAnswers = new Map<RequestId, unknown>();
  started: { threadId: string; turnId: string } | null = null;

  constructor(cli: ClaudeCliInfo) {
    super();
    this.#real = new ClaudeAgentClient(cli);
    this.readHistory = this.#real.readHistory;
    this.#real.on("notification", (notification) => {
      if (notification.method === "turn/started" && isDynamicRecord(notification.params)) {
        const { threadId, turn } = notification.params;
        if (typeof threadId === "string" && isDynamicRecord(turn) && typeof turn.id === "string")
          this.started = { threadId, turnId: turn.id };
      }
      this.emit("notification", notification);
    });
    this.#real.on("request", (request) => this.emit("request", request));
    this.#real.on("diagnostic", (message) => this.emit("diagnostic", message));
    this.#real.on("exit", (error) => this.emit("exit", error));
  }

  get running(): boolean {
    return this.#real.running;
  }

  start(): void {
    this.#real.start();
  }

  stop() {
    return this.#real.stop();
  }

  canReleaseProcess = () => this.#real.canReleaseProcess();

  releaseThread(externalThreadId: string) {
    return this.#real.releaseThread(externalThreadId);
  }

  releaseIdleThreads() {
    return this.#real.releaseIdleThreads();
  }

  request<T>(method: string, params: unknown, decoder: ResponseDecoder<T>, timeoutMs?: number) {
    if (!this.#real.running) return this.#real.request(method, params, decoder, timeoutMs);
    switch (method) {
      case "account/read":
        return providerSync(() => decoder({ account: { type: "claude", email: "claude@example.com" } }));
      case "account/rateLimits/read":
        return providerSync(() => decoder({ rateLimits: null, rateLimitsByLimitId: null }));
      case "model/list":
        return providerSync(() =>
          decoder({ data: listed.map((model) => ({ model, displayName: `Name of ${model}`, ...EFFORTS })) }),
        );
      default:
        return this.#real.request(method, params, decoder, timeoutMs);
    }
  }

  notify(): void {
    this.#real.notify();
  }

  respond(id: RequestId, result: unknown): void {
    if (typeof id === "string" && id.startsWith("e2e-tool-")) this.toolAnswers.set(id, result);
    else this.#real.respond(id, result);
  }

  respondError(id: RequestId, error: Parameters<AgentClient["respondError"]>[1]): void {
    if (typeof id === "string" && id.startsWith("e2e-tool-")) this.toolAnswers.set(id, { error });
    else this.#real.respondError(id, error);
  }
}

const unused = () => Effect.die(new Error("Not used by this check."));
const browser: AgentBrowserHost = {
  listTabs: () => [],
  toolCanUseTab: () => false,
  beginTakeover: unused,
  endTakeover: () => {},
  userControlTabFor: () => null,
  awaitUserControlRelease: unused,
  resolveUploadTarget: unused,
  handleDynamicTool: unused,
  onChanged: () => () => {},
  onControlChanged: () => () => {},
  onDocumentChanged: () => () => {},
  clearControls: () => {},
  endControl: () => {},
  close: () => Effect.void,
  clearAgentSession: () => Effect.void,
  shareTab: () => undefined,
  unshareThread: () => undefined,
  agentTab: () => null,
};

const report: {
  checks: { name: string; passed: boolean; detail?: unknown; error?: string }[];
  passed: boolean;
  error?: string;
} = { checks: [], passed: false };

async function waitFor<T>(label: string, read: () => T | null | undefined | false, timeoutMs = 20_000): Promise<T> {
  const deadline = Date.now() + timeoutMs;
  for (;;) {
    const value = read();
    if (value) return value;
    if (Date.now() > deadline) throw new Error(`Timed out waiting for ${label}.`);
    await new Promise((done) => setTimeout(done, 25));
  }
}

function turns(): { model: string; input: string }[] {
  try {
    return readFileSync(turnLog, "utf8")
      .split("\n")
      .filter(Boolean)
      .map((line) => JSON.parse(line));
  } catch {
    return [];
  }
}

function setState(limited: string[]): void {
  writeFileSync(stateFile, JSON.stringify({ limited }));
}

await writeFile(claudeExecutable, STAND_IN_CLAUDE, { mode: 0o755 });
setState([]);
const database = new CodeBotDatabase(userData);
const clients: ClaudeStandIn[] = [];

function startService() {
  const store = new AgentStore(userData, home, database);
  const mailbox = new MailboxStore(userData, store.sharedRoot, store.database);
  const service = new AgentService({
    store,
    mailbox,
    browser,
    preferredProvider: "claude",
    offProviders: AGENT_PROVIDERS.filter((provider) => provider !== "claude"),
    clientFactory: (_provider, cli) => {
      const client = new ClaudeStandIn(cli);
      clients.push(client);
      return client;
    },
  });
  return { store, mailbox, service };
}

let { store, mailbox, service } = startService();

async function restart() {
  setState([]);
  await runCauseEffect(service.stop());
  ({ store, mailbox, service } = startService());
  await runCauseEffect(service.initialize());
}

function agentOf(agentId: string) {
  const agent = store.list().find((candidate) => candidate.id === agentId);
  assert.ok(agent, `Agent ${agentId} exists.`);
  return agent;
}

function idle(agentId: string): boolean {
  return (
    !mailbox.hasUnfinishedDelivery(agentId) &&
    !service
      .listQueue(agentId)
      .deliveries.some((delivery) => ["queued", "starting", "running"].includes(delivery.status))
  );
}

async function create(name: string, model = HAIKU) {
  const agent = await runCauseEffect(
    service.createAgent({
      name,
      description: "Checks backup models.",
      avatarSeed: randomUUID(),
      avatarHue: null,
      initialMessage: "Hello.",
      provider: "claude",
      model,
    }),
  );
  await waitFor(`the first turn of ${name} to end`, () => idle(agent.id));
  return agent;
}

async function ran(action: () => Promise<unknown>, agentId: string, count = 1): Promise<string[]> {
  const before = turns().length;
  await action();
  await waitFor(`${count} turns of ${agentId}`, () => turns().length >= before + count && idle(agentId));
  return turns()
    .slice(before)
    .map((turn) => turn.model);
}

const send = (agentId: string, text: string) =>
  runCauseEffect(service.sendMessage({ agentId, text, attachmentDraftIds: [] }));

const routine = (agentId: string, instruction = "Do the routine work.") => {
  const created = service.createRoutine({
    agentId,
    name: `Routine ${randomUUID()}`,
    instruction,
    active: false,
    timezone: "UTC",
    schedule: { kind: "daily", time: "09:00" },
  });
  return runCauseEffect(service.testRoutine({ agentId, routineId: created.id }));
};

async function callTool(senderAgentId: string, tool: string, args: unknown, start: () => Promise<unknown>) {
  const client = clients.at(-1);
  assert.ok(client, "The service made a Claude client.");
  const before = turns().length;
  const earlier = client.started?.turnId;
  await start();
  await waitFor("the sender's turn to start", () => turns().length > before);
  const turn = await waitFor("the sender's turn", () =>
    client.started && client.started.turnId !== earlier ? client.started : null,
  );
  const id = `e2e-tool-${randomUUID()}`;
  client.emit("request", {
    id,
    method: "item/tool/call",
    params: { ...turn, callId: id, namespace: "codebot", tool, arguments: args },
  });
  const answer = await waitFor(`${tool} to answer`, () => client.toolAnswers.get(id));
  assert.ok(isDynamicRecord(answer) && answer.success === true, JSON.stringify(answer));
  await waitFor("the sender's turn to end", () => idle(senderAgentId));
}

async function notes(agentId: string, kind: keyof typeof MODEL_SWITCH_ITEM_TYPES) {
  const snapshot = await runCauseEffect(service.readConversation(agentId));
  return snapshot.messages
    .filter((message) => message.itemType === MODEL_SWITCH_ITEM_TYPES[kind])
    .map((message) => message.text);
}

const only = process.argv.find((value) => value.startsWith("--only="))?.slice(7);

async function check(name: string, run: () => Promise<unknown>) {
  if (only && !name.includes(only)) return;
  try {
    report.checks.push({ name, passed: true, detail: await run() });
  } catch (error) {
    report.checks.push({
      name,
      passed: false,
      error: error instanceof Error ? (error.stack ?? error.message) : String(error),
    });
    await restart();
  }
}

try {
  await runCauseEffect(service.initialize());

  await check("a task that a Haiku agent hands out keeps Haiku and is not refused", async () => {
    const agent = await create("Delegator");
    const task = (title: string) => ({ title, brief: "Read the list and report." });
    const person = await ran(
      () => callTool(agent.id, "start_task", task("From a person"), () => send(agent.id, "hold-turn")),
      agent.id,
      2,
    );
    const unattended = await ran(
      () => callTool(agent.id, "start_task", task("From a routine"), () => routine(agent.id, "hold-turn")),
      agent.id,
      2,
    );
    for (const models of [person, unattended])
      assert.ok(
        models.every((model) => model === HAIKU),
        models.join(", "),
      );
    assert.equal(agentOf(agent.id).model, HAIKU);
    return { person, unattended };
  });

  const backup = async (name: string, order: AgentBackupModels["order"]) => {
    await restart();
    const agent = await create(name, SONNET);
    await runCauseEffect(service.updateAgent({ agentId: agent.id, backupModels: { automatic: true, order } }));
    setState([SONNET]);
    return agent;
  };

  await check("the automatic backup does not use Haiku: the work waits and the chat says why", async () => {
    const order = [{ provider: "claude" as const, model: HAIKU }];
    const agent = await backup("Waits", order);
    const before = turns().length;
    const receipt = await send(agent.id, "Wait for the limit.");
    const deliveryId = receipt.deliveries[0]?.id ?? "";
    await waitFor("the message to wait", () => {
      const status = mailbox.getDelivery(deliveryId)?.delivery.status;
      return turns().length > before && status === "queued";
    });
    await new Promise((done) => setTimeout(done, 1_000));
    assert.deepEqual(
      turns()
        .slice(before)
        .map((turn) => turn.model),
      [SONNET],
      "Haiku does not run.",
    );
    assert.equal(agentOf(agent.id).model, SONNET);
    assert.deepEqual(agentOf(agent.id).backupModels?.order, order, "The saved order is the same.");
    const shown = await notes(agent.id, "haiku-skipped");
    assert.deepEqual(shown, [sourceText("error.agent.backupModelsOnlyHaiku")], "The chat says why.");
    await restart();
    await waitFor("the message to run after the limit", () => {
      return mailbox.getDelivery(deliveryId)?.delivery.status === "completed";
    });
    return { shown };
  });

  await check("the automatic backup skips Haiku and uses the next saved model", async () => {
    const order = [
      { provider: "claude" as const, model: HAIKU },
      { provider: "claude" as const, model: OPUS },
    ];
    const agent = await backup("Skips", order);
    assert.deepEqual(await ran(() => send(agent.id, "Go on."), agent.id, 2), [SONNET, OPUS]);
    assert.equal(agentOf(agent.id).model, OPUS);
    assert.deepEqual(agentOf(agent.id).backupModels?.order, order, "The saved order is the same.");
    return order;
  });

  report.passed = report.checks.every((entry) => entry.passed);
} catch (error) {
  report.error = error instanceof Error ? (error.stack ?? error.message) : String(error);
} finally {
  if (!report.passed) process.exitCode = 1;
  await runCauseEffect(service.stop()).catch(() => {});
  database.close();
  mkdirSync(OUT, { recursive: true });
  writeFileSync(join(OUT, "report.json"), `${JSON.stringify(report, null, 2)}\n`);
  await rm(root, { recursive: true, force: true });
  for (const entry of report.checks)
    process.stdout.write(`${entry.passed ? "PASS" : "FAIL"} ${entry.name}\n${entry.error ? `${entry.error}\n` : ""}`);
  process.stdout.write(`${report.passed ? "PASS" : "FAIL"} ${join(OUT, "report.json")}\n`);
  if (report.error) process.stdout.write(`${report.error}\n`);
}
