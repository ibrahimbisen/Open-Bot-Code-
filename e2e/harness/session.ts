import { readFileSync, statSync, writeFileSync } from "node:fs";
import { mkdir, mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { parseArgs } from "node:util";
import { startEgressProxy } from "../mocks/egress-proxy";
import { startTelegramMock } from "../mocks/telegram";
import { startWebMock } from "../mocks/web";
import { SCENARIOS } from "../scenarios/index";
import { startRenderer } from "./app-build";
import { call, conversation, replies } from "./codebot";
import { addIpcCounts, emptyIpcCounts, type IpcCounts, type QuitResult, RunningApp } from "./electron-app";
import { appEnvironment, makeFolders, writeChildLauncher, writeCodexLauncher, writeProviderFakes } from "./environment";
import { type FlagProfile, folderName, profileByName } from "./flags";
import { freePort } from "./ports";
import { killTree, type ProcessInfo, rustSidecars, stillRunning } from "./processes";
import {
  Blocked,
  errorText,
  type Scenario,
  type ScenarioContext,
  type ScenarioPhase,
  type ScenarioResult,
  Skipped,
  until,
} from "./scenario";

export interface RunManifest {
  runId: string;
  electron: string;
  binaryOverrides: Record<string, string>;
}

export interface LaunchRecord {
  label: string;
  ok: boolean;
  ms: number;
  error: string | null;
  quit: QuitResult | null;
  errorLines: string[];
}

export interface SessionResult {
  profile: FlagProfile;
  startedAt: string;
  ms: number;
  scenarios: ScenarioResult[];
  launches: LaunchRecord[];
  sidecarsSeen: string[];
  sidecarsMissing: string[];
  crashOrphans: string[];
  egressBlocked: string[];
  codexEvents: Record<string, number>;
  error: string | null;
}

const SCENARIO_TIMEOUT_MS = 240_000;
const SESSION_LIMIT_MS = 20 * 60_000;

const { values } = parseArgs({
  options: {
    "run-dir": { type: "string" },
    profile: { type: "string" },
    only: { type: "string" },
    exact: { type: "boolean", default: false },
    "out-dir": { type: "string" },
    keep: { type: "boolean", default: false },
  },
});

const runDir = values["run-dir"];
const profileName = values.profile;
if (!runDir || !profileName)
  throw new Error(
    "Usage: session.ts --run-dir <dir> --profile <name> [--only a,b [--exact]] [--out-dir <dir>] [--keep]",
  );
const manifest: RunManifest = JSON.parse(readFileSync(join(runDir, "manifest.json"), "utf8"));
const profile = profileByName(profileName);
const chosenIds = values.only ? values.only.split(",").map((id) => id.trim()) : null;
const only = chosenIds ? new Set(values.exact ? chosenIds : ["boot", "agent", ...chosenIds]) : null;
const outDir = values["out-dir"] ?? join(runDir, "profiles", folderName(profile.name));
await mkdir(outDir, { recursive: true });

const log = (message: string) => process.stdout.write(`[${profile.name}] ${message}\n`);

function errorLinesSince(path: string, offset: number): string[] {
  try {
    const text = readFileSync(path, "utf8").slice(offset);
    return text
      .split("\n")
      .filter((line) => / (ERROR|FATAL) |panicked at|thread '.*' panicked/u.test(line))
      .map((line) => line.slice(0, 600))
      .slice(0, 40);
  } catch {
    return [];
  }
}

const RUST_TROUBLE = [
  /Rust.*TypeScript/u,
  /A port call of the Rust/u,
  /did not answer .+ in \d+ ms/u,
  /not restarted any more/u,
];

function rustTroubleLines(): Map<string, number> {
  const counts = new Map<string, number>();
  for (const label of ["A", "B", "C"]) {
    let text = "";
    try {
      text = readFileSync(join(outDir, `app-${label}.log`), "utf8");
    } catch {
      continue;
    }
    for (const line of text.split("\n")) {
      if (line.includes("[main] Quitting:")) break;
      if (!/ (WARN|ERROR) /u.test(line) || !RUST_TROUBLE.some((pattern) => pattern.test(line))) continue;
      const message = line
        .replace(/^\S+ /u, "")
        .replace(/ \{.*$/u, "")
        .slice(0, 240);
      counts.set(message, (counts.get(message) ?? 0) + 1);
    }
  }
  return counts;
}

const RUST_STOP_TROUBLE = /The Rust sidecar did not (exit after|stop cleanly)/u;

function rustStopLines(label: string): string[] {
  let text = "";
  try {
    text = readFileSync(join(outDir, `app-${label}.log`), "utf8");
  } catch {
    return [];
  }
  const lines = text.split("\n");
  const quitAt = lines.findLastIndex((line) => line.includes("[main] Quitting:"));
  if (quitAt < 0) return [];
  return lines
    .slice(quitAt + 1)
    .filter((line) => RUST_STOP_TROUBLE.test(line))
    .map((line) => line.replace(/^\S+ /u, "").slice(0, 240));
}

const STALE_TURN = "A chat turn that no provider runs held the agent's queue. It ends as interrupted.";

function staleTurnSettles(): Record<string, string[]> {
  const settled: Record<string, string[]> = {};
  for (const label of ["A", "B", "C"]) {
    let text = "";
    try {
      text = readFileSync(join(outDir, `app-${label}.log`), "utf8");
    } catch {
      continue;
    }
    const quitAt = text.indexOf("[main] Quitting:");
    const beforeQuit = quitAt < 0 ? text : text.slice(0, quitAt);
    settled[label] = beforeQuit
      .split("\n")
      .filter((line) => line.includes(STALE_TURN))
      .map((line) => /"turnId":"([^"]+)"/u.exec(line)?.[1] ?? "?");
  }
  return settled;
}

function missingLogLines(): string[] {
  const wanted = profile.logLines ?? [];
  if (wanted.length === 0) return [];
  let text = "";
  try {
    text = readFileSync(join(outDir, "app-A.log"), "utf8");
  } catch {
    return [...wanted];
  }
  const quitAt = text.indexOf("[main] Quitting:");
  const beforeQuit = quitAt < 0 ? text : text.slice(0, quitAt);
  return wanted.filter((line) => !beforeQuit.includes(line));
}

function logSize(path: string): number {
  try {
    return statSync(path).size;
  } catch {
    return 0;
  }
}

interface CodexLogEntry {
  turnEnded?: string;
  status?: string;
  toolCall?: string;
  unknownMethod?: string;
  threadStarted?: string;
  turnStarted?: string;
  toolsFailed?: string;
}

function codexKey(entry: CodexLogEntry): string {
  if (entry.turnEnded !== undefined) return `turnEnded:${entry.status ?? "?"}`;
  if (entry.toolCall !== undefined) return `toolCall:${entry.toolCall}`;
  if (entry.unknownMethod !== undefined) return `unknownMethod:${entry.unknownMethod}`;
  if (entry.toolsFailed !== undefined) return "toolsFailed";
  if (entry.threadStarted !== undefined) return "threadStarted";
  if (entry.turnStarted !== undefined) return "turnStarted";
  return "other";
}

function codexEvents(path: string): Record<string, number> {
  const counts: Record<string, number> = {};
  try {
    for (const line of readFileSync(path, "utf8").split("\n")) {
      if (!line.trim()) continue;
      const entry: CodexLogEntry = JSON.parse(line);
      const key = codexKey(entry);
      counts[key] = (counts[key] ?? 0) + 1;
    }
  } catch {}
  return counts;
}

async function withTimeout<T>(promise: Promise<T>, ms: number, label: string): Promise<T> {
  let timer: NodeJS.Timeout | undefined;
  const timeout = new Promise<never>((_, reject) => {
    timer = setTimeout(() => reject(new Error(`${label} took longer than ${ms} ms.`)), ms);
  });
  try {
    return await Promise.race([promise, timeout]);
  } finally {
    clearTimeout(timer);
  }
}

const started = Date.now();
const result: SessionResult = {
  profile,
  startedAt: new Date().toISOString(),
  ms: 0,
  scenarios: [],
  launches: [],
  sidecarsSeen: [],
  sidecarsMissing: [],
  crashOrphans: [],
  egressBlocked: [],
  codexEvents: {},
  error: null,
};
const root = await mkdtemp(join(tmpdir(), `codebot-e2e-${folderName(profile.name)}-`));
const folders = await makeFolders(root);
const codexLog = join(outDir, "codex.jsonl");
writeFileSync(codexLog, "");
const web = await startWebMock();
const telegram = await startTelegramMock();
const egress = await startEgressProxy();
const renderer = await startRenderer(await freePort());
const codexLauncher = await writeCodexLauncher(folders);
const providers = await writeProviderFakes(folders, {
  claude: join(outDir, "claude.jsonl"),
  acp: join(outDir, "acp.jsonl"),
});
writeFileSync(providers.claudeLog, "");
writeFileSync(providers.acpLog, "");
const childLauncher = await writeChildLauncher(folders, manifest.electron, egress.origin);
const env = appEnvironment({
  folders,
  profile,
  binaryOverrides: manifest.binaryOverrides,
  rendererUrl: renderer.url,
  codexLauncher,
  codexLog,
  providers,
  proxyUrl: egress.origin,
  messagingMockOrigin: telegram.origin,
});
const seen = new Set<string>();
const state = new Map<string, string>();
const ipcByScenario = new Map<string, IpcCounts>();

async function recordIpc(running: RunningApp, bucket: string): Promise<void> {
  const counts = await running.drainIpc();
  if (!counts) return;
  const total = ipcByScenario.get(bucket) ?? emptyIpcCounts();
  addIpcCounts(total, counts);
  ipcByScenario.set(bucket, total);
}
const live: { app: RunningApp | null; sampler: NodeJS.Timeout | null } = { app: null, sampler: null };

function sample(): void {
  const running = live.app;
  if (!running?.running) return;
  try {
    for (const name of rustSidecars(running.tree())) seen.add(name);
  } catch {}
}

async function launch(label: string): Promise<RunningApp | null> {
  const logPath = join(outDir, `app-${label}.log`);
  const launchStarted = Date.now();
  const record: LaunchRecord = { label, ok: false, ms: 0, error: null, quit: null, errorLines: [] };
  result.launches.push(record);
  log(`launch ${label}`);
  try {
    const running = await RunningApp.launch({
      electron: manifest.electron,
      profileDir: folders.profile,
      env,
      rendererUrl: renderer.url,
      cdpPort: await freePort(),
      inspectorPort: await freePort(),
      logPath,
      hideWindows: true,
      childLauncher,
      resetWorkerArgv: !profile.keepWorkerArgv,
      extraArgs: [`--proxy-server=${egress.origin}`],
    });
    record.ok = true;
    record.ms = Date.now() - launchStarted;
    live.app = running;
    live.sampler = setInterval(sample, 2_000);
    sample();
    log(`launch ${label} ready in ${record.ms} ms`);
    return running;
  } catch (error) {
    record.error = errorText(error);
    record.ms = Date.now() - launchStarted;
    record.errorLines = errorLinesSince(logPath, 0);
    log(`launch ${label} failed: ${record.error}`);
    return null;
  }
}

async function quit(label: string): Promise<QuitResult | null> {
  const running = live.app;
  if (!running) return null;
  sample();
  if (live.sampler) clearInterval(live.sampler);
  live.sampler = null;
  const record = result.launches.find((entry) => entry.label === label);
  const quitResult = await running.quit(60_000);
  if (record) {
    record.quit = quitResult;
    record.errorLines = errorLinesSince(join(outDir, `app-${label}.log`), 0);
  }
  live.app = null;
  log(
    `quit ${label}: exited=${quitResult.exited} code=${quitResult.exitCode} leftovers=${quitResult.leftovers.length}`,
  );
  return quitResult;
}

function context(running: RunningApp): ScenarioContext {
  return {
    app: running,
    page: running.mainPage(),
    profile,
    env,
    mocks: { web, telegram, egress },
    codexLog,
    providers,
    workspace: folders.workspace,
    state,
    note: (message) => log(message),
  };
}

async function runScenario(scenario: Scenario, running: RunningApp, logPath: string): Promise<void> {
  const offset = logSize(logPath);
  const scenarioStarted = Date.now();
  log(`scenario ${scenario.id} ...`);
  await recordIpc(running, `between:${scenario.phase}`);
  const entry: ScenarioResult = { id: scenario.id, phase: scenario.phase, status: "pass", ms: 0, outcome: {} };
  try {
    const returned = await withTimeout(scenario.run(context(running)), SCENARIO_TIMEOUT_MS, scenario.id);
    entry.outcome = returned.outcome;
    if (returned.evidence) entry.evidence = returned.evidence;
  } catch (error) {
    if (error instanceof Skipped) entry.status = "skip";
    else if (error instanceof Blocked) {
      entry.status = "blocked";
      entry.evidence = error.evidence;
    } else entry.status = "fail";
    entry.detail = errorText(error).slice(0, 1_500);
  }
  entry.ms = Date.now() - scenarioStarted;
  await recordIpc(running, scenario.id);
  const errors = errorLinesSince(logPath, offset);
  if (errors.length > 0) entry.evidence = { ...entry.evidence, appErrors: errors.slice(0, 12) };
  result.scenarios.push(entry);
  log(
    `scenario ${scenario.id}: ${entry.status} (${entry.ms} ms)${entry.detail ? ` ${entry.detail.slice(0, 300)}` : ""}`,
  );
}

function skipPhase(phase: ScenarioPhase, reason: string, failId: string | null = null): void {
  for (const scenario of SCENARIOS.filter((entry) => entry.phase === phase && wanted(entry))) {
    const status = scenario.id === failId ? "fail" : "skip";
    result.scenarios.push({ id: scenario.id, phase, status, ms: 0, outcome: {}, detail: reason });
  }
}

function launchError(reason: string): string {
  const error = result.launches.at(-1)?.error;
  return error ? `${reason} ${error}` : reason;
}

function wanted(scenario: Scenario): boolean {
  return only === null || only.has(scenario.id);
}

function shutdownScenario(id: string, phase: ScenarioPhase, quitResult: QuitResult | null, label: string): void {
  if (!quitResult) return;
  const leftovers = quitResult.leftovers.map((row) => row.command.slice(0, 160));
  const clean = quitResult.exited && quitResult.signal === null && quitResult.exitCode === 0;
  const ok = clean && quitResult.leftovers.length === 0;
  const stopLines = rustStopLines(label);
  result.scenarios.push({
    id,
    phase,
    status: ok ? "pass" : "fail",
    ms: quitResult.ms,
    outcome: {
      exited: quitResult.exited,
      cleanExit: clean,
      leftoverProcesses: leftovers.length,
      rustSidecarsStoppedOnRequest: stopLines.length === 0,
    },
    evidence: {
      exitCode: quitResult.exitCode,
      signal: quitResult.signal,
      leftovers,
      quitError: quitResult.quitError,
      ...(stopLines.length > 0 ? { rustStopLines: stopLines } : {}),
    },
    ...(ok
      ? {}
      : {
          detail: !quitResult.exited
            ? "The app did not exit within 60 s."
            : !clean
              ? `The app exited with code ${quitResult.exitCode} and signal ${quitResult.signal}.`
              : `Processes left after quit: ${leftovers.join(" | ")}`,
        }),
  });
}

async function startCrashTurn(running: RunningApp): Promise<void> {
  const id = state.get("agentId");
  if (!id) return;
  const page = running.mainPage();
  const before = new Set((await conversation(page, id)).messages.map((message) => message.id));
  await call(page, "agent.sendMessage", {
    agentId: id,
    text: "Write slowly. [slow deltas=900 ms=100]",
    clientMessageId: crypto.randomUUID(),
  });
  const streaming = await until(
    "the slow turn streams",
    () => conversation(page, id),
    (value) =>
      value.activeTurnId !== null &&
      replies(value).some((message) => !before.has(message.id) && message.text.includes("E2E reply:")),
    60_000,
    300,
  );
  state.set("crashTurnStarted", "yes");
  state.set("crashTurnId", streaming.activeTurnId ?? "");
}

async function crashApp(running: RunningApp): Promise<void> {
  sample();
  if (live.sampler) clearInterval(live.sampler);
  live.sampler = null;
  const tree: ProcessInfo[] = running.tree();
  running.inspector?.close();
  try {
    process.kill(running.pid, "SIGKILL");
  } catch {}
  await running.waitForExit(10_000);
  await new Promise((done) => setTimeout(done, 8_000));
  const orphans = stillRunning(tree);
  result.crashOrphans = orphans.map((row) => row.command.slice(0, 200));
  state.set("crashOrphans", rustSidecars(orphans).join(","));
  const rustOrphans = rustSidecars(orphans);
  result.scenarios.push({
    id: "crash-orphans",
    phase: "crash",
    status: rustOrphans.length === 0 ? "pass" : "fail",
    ms: 0,
    outcome: { rustOrphans: rustOrphans.length },
    evidence: { orphans: result.crashOrphans, rustOrphans },
    ...(rustOrphans.length === 0
      ? {}
      : { detail: `Rust processes kept running after the app was killed: ${rustOrphans.join(", ")}` }),
  });
  killTree(orphans);
  await running.kill();
  live.app = null;
}

const LAZY_SIDECARS: Record<string, string[]> = {
  "codebot-browser-host": ["browser", "tools"],
  "codebot-db-host": ["tools"],
};

function startedByWantedScenario(name: string): boolean {
  const starters = LAZY_SIDECARS[name];
  return only === null || starters === undefined || starters.some((id) => only.has(id));
}

let finished = false;

async function finish(): Promise<void> {
  if (finished) return;
  finished = true;
  if (live.sampler) clearInterval(live.sampler);
  if (live.app) await live.app.kill().catch(() => undefined);
  result.sidecarsSeen = [...seen].sort();
  result.sidecarsMissing = profile.sidecars.filter((name) => !seen.has(name) && startedByWantedScenario(name));
  const unexpected = profile.name === "off" ? result.sidecarsSeen : [];
  const trouble = rustTroubleLines();
  const troubleCount = [...trouble.values()].reduce((sum, count) => sum + count, 0);
  const missingLines = missingLogLines();
  const problems = [
    ...(result.sidecarsMissing.length > 0
      ? [`Expected Rust processes never ran: ${result.sidecarsMissing.join(", ")}.`]
      : []),
    ...(unexpected.length > 0 ? [`Rust processes ran with every flag off: ${unexpected.join(", ")}.`] : []),
    ...(missingLines.length > 0
      ? [`The first launch never logged that the Rust part is on: ${missingLines.join(" | ")}`]
      : []),
    ...(troubleCount > 0
      ? [
          `The app log shows Rust calls that failed or fell back to TypeScript (${troubleCount} lines before quit): ${[
            ...trouble,
          ]
            .map(([message, count]) => `${count}x ${message}`)
            .join(" | ")}`,
        ]
      : []),
  ];
  const settled = staleTurnSettles();
  const crashTurn = state.get("crashTurnId") ?? null;
  const settledLive = Object.values(settled)
    .flat()
    .filter((turnId) => turnId !== crashTurn);
  result.scenarios.push({
    id: "turn-ends",
    phase: "first",
    status: "pass",
    ms: 0,
    outcome: { liveTurnEndedAsInterrupted: settledLive.length > 0 },
    evidence: { perLaunch: settled, crashTurn, settledLive },
  });
  result.scenarios.push({
    id: "rust-live",
    phase: "first",
    status: problems.length === 0 ? "pass" : "fail",
    ms: 0,
    outcome: {
      expectedSidecarsRan: result.sidecarsMissing.length === 0,
      unexpectedSidecars: unexpected.length,
      rustFallbackLines: troubleCount,
      partsLogged: missingLines.length === 0,
    },
    evidence: {
      seen: result.sidecarsSeen,
      expected: profile.sidecars,
      missing: result.sidecarsMissing,
      fallbacks: Object.fromEntries(trouble),
      missingLogLines: missingLines,
    },
    ...(problems.length > 0 ? { detail: problems.join(" ") } : {}),
  });
  writeFileSync(join(outDir, "ipc.json"), `${JSON.stringify(Object.fromEntries(ipcByScenario), null, 2)}\n`);
  result.egressBlocked = egress.blockedHosts();
  result.codexEvents = codexEvents(codexLog);
  result.ms = Date.now() - started;
  writeFileSync(join(outDir, "result.json"), `${JSON.stringify(result, null, 2)}\n`);
  await renderer.close().catch(() => undefined);
  await Promise.all(
    [web.close(), telegram.close(), egress.close()].map((closing) =>
      withTimeout(closing, 5_000, "closing a mock").catch(() => undefined),
    ),
  );
  if (!values.keep) await rm(root, { recursive: true, force: true, maxRetries: 3 }).catch(() => undefined);
  log(`done in ${Math.round(result.ms / 1000)} s`);
}

const watchdog = setTimeout(() => {
  result.error = `The session took longer than ${SESSION_LIMIT_MS / 60_000} minutes and was stopped.`;
  log(result.error);
  finish().then(
    () => process.exit(2),
    () => process.exit(2),
  );
}, SESSION_LIMIT_MS);

try {
  log(`flags ${JSON.stringify(profile.flags)}`);
  const first = await launch("A");
  if (!first) {
    skipPhase("first", launchError("The app did not start."), "boot");
    skipPhase("restart", "The app did not start.");
    skipPhase("crash", "The app did not start.");
  } else {
    for (const scenario of SCENARIOS.filter((entry) => entry.phase === "first" && wanted(entry))) {
      if (!first.running) {
        result.scenarios.push({
          id: scenario.id,
          phase: "first",
          status: "fail",
          ms: 0,
          outcome: {},
          detail: "The app exited.",
        });
        continue;
      }
      await runScenario(scenario, first, join(outDir, "app-A.log"));
    }
    const firstQuit = await quit("A");
    if (firstQuit) state.set("quitFirst", JSON.stringify({ exited: firstQuit.exited, ms: firstQuit.ms }));
    shutdownScenario("shutdown", "first", firstQuit, "A");

    const second = await launch("B");
    if (!second) {
      skipPhase("restart", "The app did not start again on the same profile.");
      skipPhase("crash", "The app did not start again on the same profile.");
      result.scenarios.push({
        id: "relaunch",
        phase: "restart",
        status: "fail",
        ms: 0,
        outcome: { relaunched: false },
        detail: result.launches.at(-1)?.error ?? "The relaunch failed.",
      });
    } else {
      for (const scenario of SCENARIOS.filter((entry) => entry.phase === "restart" && wanted(entry))) {
        await runScenario(scenario, second, join(outDir, "app-B.log"));
      }
      const crashWanted = SCENARIOS.some((entry) => entry.phase === "crash" && wanted(entry));
      if (crashWanted) {
        await startCrashTurn(second).catch((error: unknown) => log(`crash turn did not start: ${errorText(error)}`));
        await crashApp(second);
        const third = await launch("C");
        if (!third) skipPhase("crash", launchError("The app did not start after it was killed."), "crash");
        else {
          for (const scenario of SCENARIOS.filter((entry) => entry.phase === "crash" && wanted(entry))) {
            await runScenario(scenario, third, join(outDir, "app-C.log"));
          }
          shutdownScenario("shutdown-after-crash", "crash", await quit("C"), "C");
        }
      } else {
        await quit("B");
      }
    }
  }
} catch (error) {
  result.error = errorText(error);
  log(`session error: ${result.error}`);
} finally {
  clearTimeout(watchdog);
  await finish();
}
process.exit(0);
