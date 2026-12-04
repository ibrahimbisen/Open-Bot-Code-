import assert from "node:assert/strict";
import { EventEmitter } from "node:events";
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { mkdtemp } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { AGENT_PROVIDERS, type AgentBackgroundProcess, defaultProviderModel } from "@codebot/contracts/ipc";
import { Effect } from "effect";
import type { AgentBrowserHost } from "../src/backend/agent/turn-lifecycle";
import type { AgentClient, DiagnosticOrigin } from "../src/backend/agent-client";
import type { ClaudeCliInfo } from "../src/backend/cli";
import type { AppServerNotification, AppServerRequest, RequestId, ResponseDecoder } from "../src/backend/protocol";
import { providerSync } from "../src/backend/provider-client-effects";
import type { ReadProviderHistory } from "../src/backend/provider-history";
import { standInPath, writeStandInScript } from "./stand-in-program";
import { removeTestFolder } from "./test-folder";

const OUT = resolve(import.meta.dirname, "../.codebot-build/claude-background-processes-e2e");
const root = await mkdtemp(join(tmpdir(), "codebot-claude-background-processes-"));
const userData = join(root, "user-data");
const home = join(root, "home");
const processLog = join(root, "claude-processes.jsonl");
const claudeExecutable = standInPath(join(root, "claude"));
const CLAUDE_MODEL = defaultProviderModel("claude");
const FAKE_TOKEN = `ghp_${"a1B2c3D4e5".repeat(4).slice(0, 36)}`;

process.env.HOME = home;
process.env.USERPROFILE = home;
process.env.CODEBOT_CLAUDE_PATH = claudeExecutable;
mkdirSync(home, { recursive: true });

const { AgentService } = await import("../src/backend/agent-service");
const { AgentStore } = await import("../src/backend/agent-store");
const { ClaudeAgentClient } = await import("../src/backend/claude-client");
const { runCauseEffect } = await import("../src/backend/effect-boundary");
const { processesByAgent, runningProcessCounts } = await import(
  "../src/renderer/src/features/agents/background-activity"
);
const { MailboxStore } = await import("../src/backend/mailbox-store");
const { CodeBotDatabase } = await import("../src/backend/codebot-database");

const STAND_IN_CLAUDE = `#!${process.execPath}
const fs = require("node:fs");
const { randomUUID } = require("node:crypto");
const args = process.argv.slice(2);
if (args.includes("--version")) {
  process.stdout.write("2.1.336 (Claude Code)\\n");
  process.exit(0);
}
const option = (name) => {
  const index = args.findIndex((arg) => arg === name || arg.startsWith(name + "="));
  if (index < 0) return null;
  return args[index] === name ? (args[index + 1] ?? null) : args[index].slice(name.length + 1);
};
const root = ${JSON.stringify(root)};
const resume = option("--resume");
const sessionId = resume ?? option("--session-id") ?? randomUUID();
const log = (entry) => fs.appendFileSync(${JSON.stringify(processLog)}, JSON.stringify({ pid: process.pid, ...entry }) + "\\n");
log({ event: "start", resume, sessionId });
const exit = () => {
  log({ event: "exit" });
  process.exit(0);
};
process.on("SIGTERM", exit);
const write = (message) => process.stdout.write(JSON.stringify({ ...message, session_id: sessionId, uuid: randomUUID() }) + "\\n");
const assistant = (content) =>
  write({ type: "assistant", parent_tool_use_id: null, message: { id: "msg_" + randomUUID(), type: "message",
    role: "assistant", model: ${JSON.stringify(CLAUDE_MODEL)}, content, stop_reason: null,
    usage: { input_tokens: 1, output_tokens: 1 } } });
const toolResult = (id, text) =>
  write({ type: "user", parent_tool_use_id: null, tool_use_result: { stdout: text },
    message: { role: "user", content: [{ type: "tool_result", tool_use_id: id, content: [{ type: "text", text }] }] } });
const result = (text) =>
  write({ type: "result", subtype: "success", is_error: false, result: text, duration_ms: 1, duration_api_ms: 1,
    num_turns: 1, total_cost_usd: 0, usage: { input_tokens: 1, output_tokens: 1 }, permission_denials: [] });
const live = new Map();
const taskOf = (name) => "b" + sessionId.slice(0, 6) + name.toLowerCase();
const roster = () =>
  write({ type: "system", subtype: "background_tasks_changed", tasks: [...live].map(([name, task]) => ({
    task_id: taskOf(name), task_type: task.type, description: task.description, ...(task.ambient ? { ambient: true } : {}) })) });
const launch = (name, type, tool, input, options = {}) => {
  const id = "toolu_" + randomUUID();
  assistant([{ type: "tool_use", id, name: tool, input }]);
  const task = { type, description: input.description, toolUseId: id, ambient: options.ambient === true };
  if (options.foreground) {
    write({ type: "system", subtype: "task_started", task_id: taskOf(name), tool_use_id: id, description: input.description,
      task_type: type, is_backgrounded: false });
    write({ type: "system", subtype: "task_notification", task_id: taskOf(name), tool_use_id: id, status: "completed",
      output_file: "", summary: "Command finished." });
    toolResult(id, "done");
    return;
  }
  live.set(name, task);
  roster();
  write({ type: "system", subtype: "task_started", task_id: taskOf(name), tool_use_id: id, description: input.description,
    task_type: type, ...(type === "local_bash" ? { is_backgrounded: true } : {}), ...(options.ambient ? { ambient: true } : {}) });
  toolResult(id, "Command running in background with ID: " + taskOf(name));
};
const calls = {
  bg: (name) => launch(name, "local_bash", "Bash", { command: "sleep " + name, description: "Run " + name, run_in_background: true }),
  fg: (name) => launch(name, "local_bash", "Bash", { command: "echo " + name, description: "Echo " + name }, { foreground: true }),
  monitor: (name) => launch(name, "monitor", "Monitor", { command: "tail -f " + name + ".log", description: "Watch " + name, timeout_ms: 1000 }),
  ambient: (name) => launch(name, "local_bash", "Bash", { command: "watch " + name, description: "Ambient " + name, run_in_background: true }, { ambient: true }),
  done: (name) => {
    const task = live.get(name);
    const outputFile = root + "/" + taskOf(name) + ".output";
    const lines = Array.from({ length: 200 }, (_, index) => "line " + (index + 1));
    fs.writeFileSync(outputFile, lines.join("\\n") + "\\ntoken ${FAKE_TOKEN}\\nlast line\\n");
    live.delete(name);
    write({ type: "system", subtype: "task_updated", task_id: taskOf(name), patch: { status: "completed" } });
    write({ type: "system", subtype: "task_notification", task_id: taskOf(name), tool_use_id: task.toolUseId,
      status: "completed", output_file: outputFile, summary: 'Background command "' + task.description + '" completed (exit code 3)' });
    roster();
  },
  vanish: (name) => {
    live.delete(name);
    roster();
  },
};
const run = (line) => {
  for (const [, name, list] of line.matchAll(/(\\w+)=([A-Z,]+)/g)) for (const one of list.split(",")) calls[name]?.(one);
};
const turn = (text) => {
  log({ event: "turn", line: text });
  run(text);
  assistant([{ type: "text", text: "Done." }]);
  result("Done.");
};
const queue = root + "/outside-turn-" + process.pid;
setInterval(() => {
  if (!fs.existsSync(queue)) return;
  const line = fs.readFileSync(queue, "utf8");
  fs.unlinkSync(queue);
  if (line === "crash") process.exit(1);
  run(line);
  log({ event: "ran", line });
}, 25).unref();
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
    if (message.type === "control_request")
      write({ type: "control_response", response: { subtype: "success", request_id: message.request_id, response: {} } });
    else if (message.type === "user") turn([...line.matchAll(/RUN:([^:]*):END/g)].at(-1)?.[1] ?? "");
  }
});
process.stdin.on("end", exit);
`;

interface ClientEvents {
  notification: [notification: AppServerNotification];
  request: [request: AppServerRequest];
  exit: [error: Error];
  diagnostic: [message: string, origin?: DiagnosticOrigin];
}

class ClaudeStandIn extends EventEmitter<ClientEvents> implements AgentClient {
  readonly provider = "claude";
  readonly contextCompaction = "native";
  readonly #real: InstanceType<typeof ClaudeAgentClient>;
  readonly readHistory: ReadProviderHistory;

  constructor(cli: ClaudeCliInfo) {
    super();
    this.#real = new ClaudeAgentClient(cli);
    this.readHistory = this.#real.readHistory;
    this.#real.on("notification", (notification) => this.emit("notification", notification));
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

  holdsBackgroundWork(threadId: string) {
    return this.#real.holdsBackgroundWork(threadId);
  }

  releaseThread(externalThreadId: string) {
    return this.#real.releaseThread(externalThreadId);
  }

  releaseIdleThreads() {
    return this.#real.releaseIdleThreads();
  }

  releaseQuietBackgroundThreads() {
    return this.#real.releaseQuietBackgroundThreads();
  }

  request<T>(method: string, params: unknown, decoder: ResponseDecoder<T>, timeoutMs?: number) {
    if (!this.#real.running) return this.#real.request(method, params, decoder, timeoutMs);
    switch (method) {
      case "account/read":
        return providerSync(() => decoder({ account: { type: "claude", email: "claude@example.com" } }));
      case "account/rateLimits/read":
        return providerSync(() => decoder({ rateLimits: null, rateLimitsByLimitId: null }));
      case "model/list":
        return providerSync(() => decoder({ data: [{ model: CLAUDE_MODEL, displayName: "Claude" }] }));
      default:
        return this.#real.request(method, params, decoder, timeoutMs);
    }
  }

  notify(): void {
    this.#real.notify();
  }

  respond(id: RequestId, result: unknown): void {
    this.#real.respond(id, result);
  }

  respondError(id: RequestId, error: Parameters<AgentClient["respondError"]>[1]): void {
    this.#real.respondError(id, error);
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

async function waitFor<T>(
  label: string,
  read: () => T | null | undefined | false | Promise<T | null | undefined | false>,
  timeoutMs = 20_000,
): Promise<T> {
  const deadline = Date.now() + timeoutMs;
  for (;;) {
    const value = await read();
    if (value) return value;
    if (Date.now() > deadline) throw new Error(`Timed out waiting for ${label}.`);
    await new Promise((done) => setTimeout(done, 25));
  }
}

interface ProcessEntry {
  pid: number;
  event: "start" | "exit" | "ran" | "turn";
  resume?: string | null;
  sessionId?: string;
  line?: string;
}
function entries(): ProcessEntry[] {
  try {
    return readFileSync(processLog, "utf8")
      .split("\n")
      .filter(Boolean)
      .map((line) => JSON.parse(line));
  } catch {
    return [];
  }
}

interface Step {
  name: string;
  processes: string[];
  running: number;
  passed: boolean;
  shown?: AgentBackgroundProcess[];
}
const report: { steps: Step[]; passed: boolean; error?: string } = { steps: [], passed: false };

function openApp() {
  const database = new CodeBotDatabase(userData);
  const store = new AgentStore(userData, home, database);
  const mailbox = new MailboxStore(userData, store.sharedRoot, store.database);
  const agents = new AgentService({
    store,
    mailbox,
    browser,
    preferredProvider: "claude",
    offProviders: AGENT_PROVIDERS.filter((provider) => provider !== "claude"),
    clientFactory: (_provider, cli) => new ClaudeStandIn(cli),
  });
  const close = async () => {
    await runCauseEffect(agents.stop()).catch(() => {});
    database.close();
  };
  return { agents, close };
}

await writeStandInScript(claudeExecutable, STAND_IN_CLAUDE);
const app = openApp();
let agentId = "";

function processes(): AgentBackgroundProcess[] {
  return processesByAgent(app.agents.getRuntimeSnapshot().backgroundProcesses)[agentId] ?? [];
}

function running(): number {
  return runningProcessCounts(processesByAgent(app.agents.getRuntimeSnapshot().backgroundProcesses))[agentId] ?? 0;
}

const byTitle = (title: string) => processes().find((process) => process.title === title);

const idle = () =>
  !app.agents
    .listQueue(agentId)
    .deliveries.some((delivery) => ["queued", "starting", "running"].includes(delivery.status));

let standInPid = 0;
function findProcess(): void {
  standInPid = entries().findLast((entry) => entry.event === "turn")?.pid ?? 0;
}

async function send(line: string): Promise<void> {
  await runCauseEffect(app.agents.sendMessage({ agentId, text: `RUN:${line}:END` }));
  await waitFor(`the turn "${line}" to end`, () => idle());
  findProcess();
}

async function outsideTurn(line: string): Promise<void> {
  const before = entries().filter((entry) => entry.event === "ran").length;
  writeFileSync(join(root, `outside-turn-${standInPid}`), line);
  await waitFor(`"${line}" to run`, () => entries().filter((entry) => entry.event === "ran").length > before);
}

async function step(name: string, check: () => boolean): Promise<void> {
  await waitFor(name, check, 4_000).catch(() => {});
  const passed = check();
  report.steps.push({
    name,
    processes: processes().map(
      (process) =>
        `${process.title} ${process.kind} ${process.status}${process.exitCode === null ? "" : ` ${process.exitCode}`}`,
    ),
    running: running(),
    passed,
    ...(passed ? {} : { shown: processes() }),
  });
}

try {
  await runCauseEffect(app.agents.initialize());
  const agent = await runCauseEffect(
    app.agents.createAgent({
      name: "Background processes",
      description: "Checks the list of background processes.",
      avatarSeed: "background-processes",
      avatarHue: null,
      initialMessage: "RUN:bg=A,B fg=F monitor=M ambient=Z:END",
      provider: "claude",
      model: CLAUDE_MODEL,
    }),
  );
  agentId = agent.id;
  await waitFor("the first turn to start", () => entries().some((entry) => entry.event === "turn"));
  await waitFor("the first turn to end", () => idle());
  findProcess();
  await step(
    "2 background commands and 1 monitor run; a foreground command and an ambient task do not show",
    () =>
      running() === 3 &&
      byTitle("Run A")?.command === "sleep A" &&
      byTitle("Run A")?.kind === "local_bash" &&
      byTitle("Watch M")?.kind === "monitor" &&
      byTitle("Watch M")?.command === "tail -f M.log" &&
      byTitle("Echo F") === undefined &&
      byTitle("Ambient Z") === undefined,
  );
  await outsideTurn("done=A");
  await step("a command ends with its exit code, summary and the tail of its output", () => {
    const done = byTitle("Run A");
    return (
      running() === 2 &&
      done?.status === "completed" &&
      done.exitCode === 3 &&
      done.endedAt !== null &&
      done.summary?.includes("exit code 3") === true &&
      done.output?.trimEnd().endsWith("last line") === true &&
      done.output.length <= 1_000 &&
      !done.output.includes(FAKE_TOKEN)
    );
  });
  await outsideTurn("vanish=B");
  await step("a command that leaves the live list with no end message is stopped", () => {
    const vanished = byTitle("Run B");
    return running() === 1 && vanished?.status === "stopped" && vanished.exitCode === null;
  });
  const crashed = standInPid;
  writeFileSync(join(root, `outside-turn-${crashed}`), "crash");
  await step(
    "the Claude process exits and its monitor is stopped",
    () => running() === 0 && byTitle("Watch M")?.status === "stopped",
  );
  await waitFor("the queue to be idle", () => idle());
  await send("bg=C");
  assert.notEqual(standInPid, crashed, "The chat still uses the process that exited.");
  await step(
    "a new Claude process starts a command and the earlier ones stay in the list",
    () =>
      running() === 1 &&
      byTitle("Run C")?.status === "running" &&
      byTitle("Run A")?.status === "completed" &&
      byTitle("Run B")?.status === "stopped",
  );
  report.passed = report.steps.length === 5 && report.steps.every((entry) => entry.passed);
} catch (error) {
  report.error = error instanceof Error ? (error.stack ?? error.message) : String(error);
} finally {
  await app.close();
  mkdirSync(OUT, { recursive: true });
  writeFileSync(join(OUT, "report.json"), `${JSON.stringify(report, null, 2)}\n`);
  await removeTestFolder(root);
  for (const { name, running: count, processes: list, passed } of report.steps)
    process.stdout.write(`${passed ? "PASS" : "FAIL"} ${name}: ${count} running; ${list.join(", ")}\n`);
  process.stdout.write(`${report.passed ? "PASS" : "FAIL"} ${join(OUT, "report.json")}\n`);
  if (report.error) process.stdout.write(`${report.error}\n`);
  if (!report.passed) process.exitCode = 1;
}
