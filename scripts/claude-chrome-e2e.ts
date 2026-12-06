import assert from "node:assert/strict";
import { existsSync, readFileSync } from "node:fs";
import { mkdir, mkdtemp, readFile, realpath, rm, writeFile } from "node:fs/promises";
import { homedir, tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { type Options, type Query, query } from "@anthropic-ai/claude-agent-sdk";
import { isDynamicRecord, isString } from "@codebot/contracts/runtime-values";
import { ClaudeAgentClient } from "../src/backend/claude-client";
import { type ClaudeCliInfo, resolveClaudeCli } from "../src/backend/cli";
import { runCauseEffect } from "../src/backend/effect-boundary";
import { type AppServerNotification, getRecord, getString } from "../src/backend/protocol";
import { createClaudeChromePreferenceStore } from "../src/main/claude-chrome-preference-store";
import { standInPath, writeStandInScript } from "./stand-in-program";

const OUT = resolve(import.meta.dirname, "../.codebot-build/claude-chrome-e2e");
const LIVE = process.argv.includes("--live");
const LIVE_MODEL = "claude-haiku-5-5";
const CHROME_SERVER = "claude-in-chrome";

type LaunchParams = { workspaceOnly?: boolean; profileGeneration?: boolean } & Partial<ReturnType<typeof folderLock>>;

interface LaunchCase {
  name: string;
  chrome: boolean;
  params: LaunchParams;
  expectChrome: boolean;
}

interface CaseResult {
  name: string;
  argv: string[];
  chromeFlag: boolean;
  noChromeFlag: boolean;
  strictMcpConfig: boolean;
  passed: boolean;
}

const report: {
  mode: "stand-in" | "live";
  passed: boolean;
  cases: CaseResult[];
  settingSwitch?: { first: boolean; second: boolean };
  persistence?: { defaultEnabled: boolean; saved: unknown; reloaded: boolean };
  live?: {
    cli: { executable: string; version: string; source: string | undefined };
    on: { extraArgs: unknown; servers: unknown; answer: string | null; turnMs: number };
    locked: { extraArgs: unknown; servers: unknown };
    nativeHostUnchanged: boolean | null;
  };
  error?: string;
} = { mode: LIVE ? "live" : "stand-in", passed: false, cases: [] };

const root = await realpath(await mkdtemp(join(tmpdir(), "codebot-claude-chrome-e2e-")));
process.env.CODEBOT_LOCK_CLAUDE_SANDBOX = "unavailable";

function threadIdOf(value: unknown): string {
  const id = getString(getRecord(value, "thread"), "id");
  if (!id) throw new Error("thread/start returned no thread id.");
  return id;
}

function folderLock(level: "normal" | "edit", workspace: string) {
  return {
    folderLock: {
      level,
      projectId: "chrome-e2e",
      allowedFolders: [workspace],
      excludedFolders: [],
      readOnlyFolders: [],
    },
  };
}

function newClient(cli: ClaudeCliInfo, chrome: () => boolean, createQuery: typeof query = query) {
  return new ClaudeAgentClient(
    cli,
    createQuery,
    undefined,
    30_000,
    () => [],
    undefined,
    undefined,
    undefined,
    undefined,
    undefined,
    undefined,
    undefined,
    () => false,
    undefined,
    chrome,
  );
}

const STAND_IN = (log: string) => `#!${process.execPath}
const fs = require("node:fs");
const args = process.argv.slice(2);
if (args.includes("--version")) {
  process.stdout.write("2.1.309 (Claude Code)\\n");
  process.exit(0);
}
fs.appendFileSync(${JSON.stringify(log)}, JSON.stringify({ pid: process.pid, argv: args }) + "\\n");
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
      process.stdout.write(JSON.stringify({ type: "control_response", response: { subtype: "success", request_id: message.request_id, response: {} } }) + "\\n");
  }
});
process.stdin.on("end", () => process.exit(0));
`;

function launchArgv(entry: unknown): string[] {
  const argv = isDynamicRecord(entry) ? entry.argv : undefined;
  return Array.isArray(argv) ? argv.filter(isString) : [];
}

async function launches(log: string): Promise<string[][]> {
  if (!existsSync(log)) return [];
  return (await readFile(log, "utf8"))
    .split("\n")
    .filter(Boolean)
    .map((line) => launchArgv(JSON.parse(line)));
}

async function waitForLaunches(log: string, count: number): Promise<string[][]> {
  const deadline = Date.now() + 15_000;
  for (;;) {
    const found = await launches(log);
    if (found.length >= count) return found;
    if (Date.now() > deadline) throw new Error(`The stand-in Claude started ${found.length} times, not ${count}.`);
    await new Promise((done) => setTimeout(done, 50));
  }
}

function caseResult(name: string, argv: string[], expectChrome: boolean): CaseResult {
  const chromeFlag = argv.includes("--chrome");
  const noChromeFlag = argv.includes("--no-chrome");
  const strictMcpConfig = argv.includes("--strict-mcp-config");
  return {
    name,
    argv,
    chromeFlag,
    noChromeFlag,
    strictMcpConfig,
    passed: strictMcpConfig && (expectChrome ? chromeFlag && !noChromeFlag : noChromeFlag && !chromeFlag),
  };
}

async function standInChecks(): Promise<void> {
  const executable = standInPath(join(root, "claude"));
  const workspace = join(root, "workspace");
  await mkdir(workspace, { recursive: true });
  const cli: ClaudeCliInfo = { executable, version: "2.1.309", source: "system" };
  const cases: LaunchCase[] = [
    { name: "on, open folder", chrome: true, params: {}, expectChrome: true },
    { name: "off, open folder", chrome: false, params: {}, expectChrome: false },
    { name: "on, workspace only", chrome: true, params: { workspaceOnly: true }, expectChrome: false },
    { name: "on, Normal folder lock", chrome: true, params: folderLock("normal", workspace), expectChrome: false },
    { name: "on, Edit folder lock", chrome: true, params: folderLock("edit", workspace), expectChrome: false },
    { name: "on, profile generation", chrome: true, params: { profileGeneration: true }, expectChrome: false },
  ];
  for (const [index, item] of cases.entries()) {
    const log = join(root, `launch-${index}.jsonl`);
    await writeStandInScript(executable, STAND_IN(log));
    const client = newClient(cli, () => item.chrome);
    client.start();
    try {
      await runCauseEffect(
        client.request("thread/start", { cwd: workspace, persistSession: false, ...item.params }, (value) => value),
      );
      const [argv = []] = await waitForLaunches(log, 1);
      report.cases.push(caseResult(item.name, argv, item.expectChrome));
    } finally {
      await runCauseEffect(client.stop()).catch(() => undefined);
    }
  }

  const switchLog = join(root, "launch-switch.jsonl");
  await writeStandInScript(executable, STAND_IN(switchLog));
  let enabled = true;
  const client = newClient(cli, () => enabled);
  client.start();
  try {
    await runCauseEffect(client.request("thread/start", { cwd: workspace, persistSession: false }, (value) => value));
    await waitForLaunches(switchLog, 1);
    enabled = false;
    await runCauseEffect(client.request("thread/start", { cwd: workspace, persistSession: false }, (value) => value));
    const [first = [], second = []] = await waitForLaunches(switchLog, 2);
    report.settingSwitch = { first: first.includes("--chrome"), second: second.includes("--chrome") };
  } finally {
    await runCauseEffect(client.stop()).catch(() => undefined);
  }

  const preferenceFile = join(root, "user-data", "codebot-claude-chrome-v1.json");
  await mkdir(join(root, "user-data"), { recursive: true });
  const store = createClaudeChromePreferenceStore(preferenceFile);
  await runCauseEffect(store.load());
  const defaultEnabled = store.get().enabled;
  await runCauseEffect(store.set({ enabled: false }));
  const saved = JSON.parse(readFileSync(preferenceFile, "utf8"));
  const reloadedStore = createClaudeChromePreferenceStore(preferenceFile);
  await runCauseEffect(reloadedStore.load());
  report.persistence = { defaultEnabled, saved, reloaded: reloadedStore.get().enabled };

  for (const item of report.cases) assert.ok(item.passed, `Launch case failed: ${item.name}`);
  assert.deepEqual(report.settingSwitch, { first: true, second: false }, "A new session reads the current setting.");
  assert.equal(defaultEnabled, true, "Claude in Chrome is on by default.");
  assert.deepEqual(saved, { version: 1, enabled: false }, "The host saves the switch.");
  assert.equal(report.persistence.reloaded, false, "The saved switch loads again after a restart.");
}

async function liveChecks(): Promise<void> {
  const cli = await runCauseEffect(resolveClaudeCli());
  const workspace = join(root, "live-workspace");
  await mkdir(workspace, { recursive: true });
  const nativeHost = join(homedir(), ".claude", "chrome", "chrome-native-host");
  const nativeHostBefore = existsSync(nativeHost) ? readFileSync(nativeHost, "utf8") : null;
  const queries: { options: Options | undefined; query: Query }[] = [];
  const createQuery = (params: Parameters<typeof query>[0]) => {
    const started = query(params);
    queries.push({ options: params.options, query: started });
    return started;
  };
  const status = async (index: number) => {
    const entry = queries[index];
    if (!entry) throw new Error("The Claude query did not start.");
    const rows = await entry.query.mcpServerStatus();
    return {
      extraArgs: entry.options?.extraArgs,
      servers: rows.map((row) => ({ name: row.name, status: row.status, ...(row.error ? { error: row.error } : {}) })),
    };
  };
  let chromeOn = true;
  const client = newClient(cli, () => chromeOn, createQuery);
  let answer: string | null = null;
  const failures: string[] = [];
  const completions = new Map<string, () => void>();
  client.on("notification", (notification: AppServerNotification) => {
    if (notification.method === "error") failures.push(JSON.stringify(notification.params));
    if (notification.method === "item/completed") {
      const item = getRecord(notification.params, "item");
      if (getString(item, "type") === "agentMessage") answer = getString(item, "text") ?? answer;
    }
    if (notification.method !== "turn/completed") return;
    const threadId = getString(notification.params, "threadId");
    if (threadId) completions.get(threadId)?.();
  });
  client.start();
  try {
    const threadId = await runCauseEffect(
      client.request(
        "thread/start",
        { cwd: workspace, model: LIVE_MODEL, persistSession: false, developerInstructions: "Answer in one word." },
        threadIdOf,
      ),
    );
    const onStatus = await status(0);
    const done = new Promise<void>((resolveDone, rejectDone) => {
      completions.set(threadId, resolveDone);
      setTimeout(() => rejectDone(new Error("The live turn did not finish in 180 seconds.")), 180_000);
    });
    const turnStarted = Date.now();
    await runCauseEffect(
      client.request(
        "turn/start",
        {
          threadId,
          model: LIVE_MODEL,
          input: [{ type: "text", text: "Reply with the single word OK. Do not use any tool." }],
        },
        (value) => value,
      ),
    );
    await done;
    const turnMs = Date.now() - turnStarted;
    if (failures.length > 0) throw new Error(`The live turn failed: ${failures.join("; ")}`);
    chromeOn = true;
    await runCauseEffect(
      client.request(
        "thread/start",
        { cwd: workspace, model: LIVE_MODEL, persistSession: false, ...folderLock("normal", workspace) },
        threadIdOf,
      ),
    );
    const lockedStatus = await status(queries.length - 1);
    const nativeHostAfter = existsSync(nativeHost) ? readFileSync(nativeHost, "utf8") : null;
    report.live = {
      cli: { executable: cli.executable, version: cli.version, source: cli.source },
      on: { ...onStatus, answer, turnMs },
      locked: lockedStatus,
      nativeHostUnchanged: nativeHostBefore === null ? null : nativeHostBefore === nativeHostAfter,
    };
    assert.deepEqual(onStatus.extraArgs && "chrome" in onStatus.extraArgs, true, "The session gets --chrome.");
    assert.ok(answer !== null, "The live session answers with Claude in Chrome on.");
    assert.deepEqual(
      lockedStatus.extraArgs && "no-chrome" in lockedStatus.extraArgs,
      true,
      "A locked session gets --no-chrome.",
    );
    assert.ok(
      !lockedStatus.servers.some((server) => server.name === CHROME_SERVER),
      "A locked session has no Claude in Chrome server.",
    );
  } finally {
    await runCauseEffect(client.stop()).catch(() => undefined);
  }
}

try {
  if (LIVE) await liveChecks();
  else await standInChecks();
  report.passed = true;
} catch (error) {
  report.error = error instanceof Error ? error.message : String(error);
} finally {
  await rm(root, { recursive: true, force: true });
}

await mkdir(OUT, { recursive: true });
await writeFile(join(OUT, `report-${report.mode}.json`), `${JSON.stringify(report, null, 2)}\n`);
process.stdout.write(`${JSON.stringify(report, null, 2)}\n`);
process.exit(report.passed ? 0 : 1);
