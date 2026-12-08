import assert from "node:assert/strict";
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { mkdtemp } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { defaultProviderModel } from "@codebot/contracts/ipc";
import { ClaudeAgentClient } from "../src/backend/claude-client";
import { runCauseEffect } from "../src/backend/effect-boundary";
import { type AppServerNotification, getRecord, getString } from "../src/backend/protocol";
import { standInPath, writeStandInScript } from "./stand-in-program";
import { removeTestFolder } from "./test-folder";

const OUT = resolve(import.meta.dirname, "../.codebot-build/claude-idle-release-e2e");
const root = await mkdtemp(join(tmpdir(), "codebot-claude-idle-release-"));
const workspace = join(root, "workspace");
const processLog = join(root, "claude-processes.jsonl");
const claudeExecutable = standInPath(join(root, "claude"));
const CLAUDE_MODEL = defaultProviderModel("claude");
const ONE_MINUTE = 60_000;
const VIRTUAL_TIMER_MIN_MS = 60_000;

process.env.HOME = join(root, "home");
process.env.USERPROFILE = process.env.HOME;
process.env.CLAUDE_CONFIG_DIR = join(root, "home", ".claude");
mkdirSync(workspace, { recursive: true });
mkdirSync(process.env.CLAUDE_CONFIG_DIR, { recursive: true });

interface VirtualTimer {
  id: number;
  due: number;
  delay: number;
  run: () => void;
  cleared: boolean;
}

const realSetTimeout = globalThis.setTimeout;
const realClearTimeout = globalThis.clearTimeout;
const virtualTimers = new Map<object, VirtualTimer>();
const armedDelays: number[] = [];
let virtualNow = 0;
let nextTimerId = 0;

function installVirtualClock(): void {
  const fakeSetTimeout = (handler: (...args: unknown[]) => void, delay?: number, ...args: unknown[]) => {
    if (typeof delay !== "number" || delay < VIRTUAL_TIMER_MIN_MS) return realSetTimeout(handler, delay, ...args);
    const handle = { unref: () => handle, ref: () => handle, hasRef: () => false };
    const timer: VirtualTimer = {
      id: nextTimerId++,
      due: virtualNow + delay,
      delay,
      run: () => handler(...args),
      cleared: false,
    };
    armedDelays.push(delay);
    virtualTimers.set(handle, timer);
    return handle;
  };
  const fakeClearTimeout = (handle: Parameters<typeof clearTimeout>[0]) => {
    for (const [key, timer] of virtualTimers) {
      if (key !== handle) continue;
      timer.cleared = true;
      virtualTimers.delete(key);
      return;
    }
    realClearTimeout(handle);
  };
  Object.assign(globalThis, { setTimeout: fakeSetTimeout, clearTimeout: fakeClearTimeout });
}

async function advance(ms: number): Promise<void> {
  const target = virtualNow + ms;
  for (;;) {
    const next = [...virtualTimers.entries()]
      .filter(([, timer]) => !timer.cleared && timer.due <= target)
      .sort(([, left], [, right]) => left.due - right.due || left.id - right.id)[0];
    if (!next) break;
    const [handle, timer] = next;
    virtualTimers.delete(handle);
    virtualNow = timer.due;
    timer.run();
    await settle();
  }
  virtualNow = target;
  await settle();
}

const settle = () => new Promise<void>((done) => realSetTimeout(done, 50));

const STAND_IN_CLAUDE = `#!${process.execPath}
const fs = require("node:fs");
const { randomUUID } = require("node:crypto");
const args = process.argv.slice(2);
if (args.includes("--version")) {
  process.stdout.write("2.1.330 (Claude Code)\\n");
  process.exit(0);
}
const option = (name) => {
  const index = args.findIndex((arg) => arg === name || arg.startsWith(name + "="));
  if (index < 0) return null;
  return args[index] === name ? (args[index + 1] ?? null) : args[index].slice(name.length + 1);
};
const resume = option("--resume");
const sessionId = resume ?? option("--session-id") ?? randomUUID();
const log = (entry) => fs.appendFileSync(${JSON.stringify(processLog)}, JSON.stringify({ pid: process.pid, sessionId, ...entry }) + "\\n");
log({ event: "start", resume });
let exited = false;
const exit = (reason) => {
  if (exited) return;
  exited = true;
  log({ event: "exit", reason });
  process.exit(0);
};
process.on("SIGTERM", () => exit("SIGTERM"));
const write = (message) => process.stdout.write(JSON.stringify(message) + "\\n");
const answer = (text) => {
  write({ type: "assistant", message: { id: "msg_" + randomUUID(), type: "message", role: "assistant",
    model: ${JSON.stringify(CLAUDE_MODEL)}, content: [{ type: "text", text }], stop_reason: null,
    usage: { input_tokens: 1, output_tokens: 1 } }, parent_tool_use_id: null, session_id: sessionId, uuid: randomUUID() });
};
const result = (text) =>
  write({ type: "result", subtype: "success", is_error: false, result: text, session_id: sessionId, uuid: randomUUID(),
    duration_ms: 1, duration_api_ms: 1, num_turns: 1, total_cost_usd: 0, usage: { input_tokens: 1, output_tokens: 1 },
    permission_denials: [] });
const marker = (name) => ${JSON.stringify(root)} + "/" + name + "-" + process.pid;
const waitForMarker = (name, then) => {
  const timer = setInterval(() => {
    if (!fs.existsSync(marker(name))) return;
    clearInterval(timer);
    then();
  }, 20);
};
const turn = (text) => {
  log({ event: "turn", text });
  if (text.includes("hold the turn")) {
    answer("Working.");
    log({ event: "holding" });
    waitForMarker("end-turn", () => {
      result("Held turn done.");
      log({ event: "turn-ended" });
    });
    return;
  }
  if (text.includes("background")) {
    answer("Started.");
    write({ type: "system", subtype: "background_tasks_changed", tasks: [{ task_id: "bg-" + process.pid,
      task_type: "local_bash", description: "sleep" }], session_id: sessionId, uuid: randomUUID() });
    result("Started.");
    log({ event: "background-started" });
    waitForMarker("finish", () => {
      write({ type: "system", subtype: "task_notification", task_id: "bg-" + process.pid, status: "completed",
        summary: "Done.", output_file: "", session_id: sessionId, uuid: randomUUID() });
      write({ type: "system", subtype: "background_tasks_changed", tasks: [], session_id: sessionId, uuid: randomUUID() });
      log({ event: "task-ended" });
      waitForMarker("answer", () => {
        answer("Background work done.");
        result("Background work done.");
        log({ event: "own-turn-ended" });
      });
    });
    return;
  }
  answer("Done.");
  result("Done.");
};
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
    else if (message.type === "user") turn(JSON.stringify(message.message));
  }
});
process.stdin.on("end", () => exit("stdin"));
`;

interface ProcessEntry {
  pid: number;
  sessionId: string;
  event: "start" | "exit" | "turn" | "holding" | "turn-ended" | "background-started" | "task-ended" | "own-turn-ended";
  resume?: string | null;
}

function entries(): ProcessEntry[] {
  if (!existsSync(processLog)) return [];
  return readFileSync(processLog, "utf8")
    .split("\n")
    .filter(Boolean)
    .map((line) => JSON.parse(line));
}

const starts = () => entries().filter((entry) => entry.event === "start");
const logged = (pid: number, event: ProcessEntry["event"]) =>
  entries().some((entry) => entry.pid === pid && entry.event === event);
const alive = (pid: number) => !logged(pid, "exit");
const processOf = (sessionId: string) =>
  starts()
    .filter((entry) => entry.sessionId === sessionId && alive(entry.pid))
    .map((entry) => entry.pid);

async function waitFor<T>(label: string, read: () => T | null | undefined | false, timeoutMs = 20_000): Promise<T> {
  const deadline = Date.now() + timeoutMs;
  for (;;) {
    const value = read();
    if (value) return value;
    if (Date.now() > deadline) throw new Error(`Timed out waiting for ${label}.`);
    await settle();
  }
}

interface Step {
  name: string;
  virtualMs: number;
  live: number[];
  passed: boolean;
}

const report: { steps: Step[]; armedDelays: number[]; resumedSession?: string; passed: boolean; error?: string } = {
  steps: [],
  armedDelays,
  passed: false,
};

function step(name: string, check: () => void): void {
  const entry: Step = {
    name,
    virtualMs: virtualNow,
    live: starts()
      .map((start) => start.pid)
      .filter(alive),
    passed: false,
  };
  report.steps.push(entry);
  check();
  entry.passed = true;
}

await writeStandInScript(claudeExecutable, STAND_IN_CLAUDE);
installVirtualClock();
const client = new ClaudeAgentClient({ executable: claudeExecutable, version: "2.1.330", source: "system" });
const completions = new Map<string, () => void>();
const failures: string[] = [];
client.on("notification", (notification: AppServerNotification) => {
  if (notification.method === "error") failures.push(JSON.stringify(notification.params));
  if (notification.method !== "turn/completed") return;
  const threadId = getString(notification.params, "threadId");
  if (threadId) completions.get(threadId)?.();
});

const startThread = async () => {
  const response = await runCauseEffect(
    client.request("thread/start", { cwd: workspace, model: CLAUDE_MODEL }, (value) => value),
  );
  const threadId = getString(getRecord(response, "thread"), "id");
  assert.ok(threadId, "thread/start gives no thread id.");
  return threadId;
};
const sendTurn = async (threadId: string, text: string) => {
  const done = new Promise<void>((settled) => completions.set(threadId, settled));
  await runCauseEffect(
    client.request("turn/start", { threadId, model: CLAUDE_MODEL, input: [{ type: "text", text }] }, (value) => value),
  );
  return done;
};
const runTurn = async (threadId: string, text: string) => {
  await sendTurn(threadId, text);
  completions.delete(threadId);
  assert.deepEqual(failures, [], "A turn failed.");
};

try {
  client.start();
  const threadId = await startThread();
  await runTurn(threadId, "Say hello.");
  const [first] = processOf(threadId);
  assert.ok(first, "The first turn has no Claude process.");
  await advance(ONE_MINUTE - 1_000);
  step("an idle process stays for less than 1 minute", () => {
    assert.ok(alive(first), "The idle process closed before 1 minute.");
  });
  await advance(1_000);
  await waitFor("the idle process to exit", () => !alive(first));
  step("an idle process closes after 1 minute", () => {
    assert.ok(armedDelays.includes(ONE_MINUTE), "No 1-minute idle timer was armed.");
  });

  await runTurn(threadId, "Say hello again.");
  const resumed = starts().at(-1);
  step("the next turn resumes the same session", () => {
    assert.equal(starts().length, 2, "The next turn starts one new process.");
    assert.equal(resumed?.resume, threadId, "The new process resumes the saved session.");
    assert.equal(resumed?.sessionId, threadId);
  });
  if (resumed?.resume) report.resumedSession = resumed.resume;
  const worker = resumed?.pid;
  assert.ok(worker, "The resumed process has no pid.");

  const held = sendTurn(threadId, "Please hold the turn.");
  await waitFor("the turn to hold", () => logged(worker, "holding"));
  await advance(10 * ONE_MINUTE);
  step("a running turn is not closed", () => {
    assert.ok(alive(worker), "The idle timer closed a process with a running turn.");
  });
  writeFileSync(join(root, `end-turn-${worker}`), "");
  await held;
  completions.delete(threadId);

  await runTurn(threadId, "Start background work.");
  await waitFor("the background task to start", () => logged(worker, "background-started"));
  await advance(10 * ONE_MINUTE);
  step("running background work is not closed", () => {
    assert.ok(alive(worker), "The idle timer closed a process with background work.");
  });

  writeFileSync(join(root, `finish-${worker}`), "");
  await waitFor("the background task to end", () => logged(worker, "task-ended"));
  await settle();
  await advance(4 * ONE_MINUTE);
  step("a process that waits for its own turn is not closed after 1 minute", () => {
    assert.ok(alive(worker), "The idle timer closed a process before its own turn.");
  });
  const ownTurn = new Promise<void>((settled) => completions.set(threadId, settled));
  writeFileSync(join(root, `answer-${worker}`), "");
  await ownTurn;
  completions.delete(threadId);
  await advance(4 * ONE_MINUTE);
  step("a process that ran background work keeps the 5-minute wait", () => {
    assert.ok(alive(worker), "A process that can start its own turn closed before 5 minutes.");
  });
  await advance(ONE_MINUTE);
  await waitFor("the process to exit after its own turn", () => !alive(worker));
  step("that process closes after 5 minutes", () => {
    assert.equal(starts().length, 2, "No process started after the resume.");
  });

  report.passed = report.steps.every((entry) => entry.passed);
} catch (error) {
  report.error = error instanceof Error ? (error.stack ?? error.message) : String(error);
  process.exitCode = 1;
} finally {
  await runCauseEffect(client.stop()).catch(() => {});
  mkdirSync(OUT, { recursive: true });
  writeFileSync(join(OUT, "report.json"), `${JSON.stringify(report, null, 2)}\n`);
  await removeTestFolder(root);
  for (const entry of report.steps) process.stdout.write(`${entry.passed ? "PASS" : "FAIL"} ${entry.name}\n`);
  process.stdout.write(`${report.passed ? "PASS" : "FAIL"} ${join(OUT, "report.json")}\n`);
  if (report.error) process.stdout.write(`${report.error}\n`);
}
