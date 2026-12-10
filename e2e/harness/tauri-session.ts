import { execFile, spawn } from "node:child_process";
import {
  closeSync,
  copyFileSync,
  existsSync,
  mkdirSync,
  openSync,
  readFileSync,
  statSync,
  writeFileSync,
} from "node:fs";
import { mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir, userInfo } from "node:os";
import { dirname, join } from "node:path";
import { parseArgs, promisify } from "node:util";
import { startEgressProxy } from "../mocks/egress-proxy";
import { startTelegramMock } from "../mocks/telegram";
import { startWebMock } from "../mocks/web";
import { SCENARIOS } from "../scenarios/index";
import { chromeRoot, makeFolders, writeCodexLauncher, writeProviderFakes } from "./environment";
import type { FlagProfile } from "./flags";
import { REPO } from "./paths";
import { descendants, executableName, type ProcessInfo, processTable, stillRunning } from "./processes";
import { sharedTestPaths } from "./save-dialog-hook";
import {
  type AppHandle,
  Blocked,
  errorText,
  type Scenario,
  type ScenarioContext,
  type ScenarioResult,
  Skipped,
} from "./scenario";
import { BUILT_SHELL, KEPT_SHELL, SHELL_BINARY, SHELL_PAGE_DIST, shellCommand } from "./shell";
import { StepServer, TauriPage } from "./step-server";
import {
  effectsFromLog,
  ipcFromLog,
  TAURI_OWNER,
  TAURI_SCENARIOS,
  type TauriResult,
  tauriFolder,
  webDataFromLog,
} from "./tauri";

const run = promisify(execFile);
const HELLO_LIMIT_MS = 90_000;
const SCENARIO_LIMIT_MS = 300_000;
const TERM_LIMIT_MS = 10_000;

const { values } = parseArgs({
  options: {
    "run-dir": { type: "string" },
    mode: { type: "string", default: "explorer" },
    only: { type: "string" },
    render: { type: "boolean", default: true },
    keep: { type: "boolean", default: false },
  },
});
const runDir = values["run-dir"];
if (!runDir) throw new Error("Usage: tauri-session.ts --run-dir <dir> [--mode explorer|app] [--only a,b] [--keep]");
const mode = values.mode ?? "explorer";
const folder = tauriFolder(runDir);
mkdirSync(folder, { recursive: true });
const say = (message: string) => process.stdout.write(`[tauri] ${message}\n`);
const sleep = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));
const started = Date.now();
const wantedIds = (values.only ?? TAURI_SCENARIOS.join(","))
  .split(",")
  .map((part) => part.trim())
  .filter(Boolean);
const chosen = wantedIds.map((id) => {
  const scenario = SCENARIOS.find((entry) => entry.id === id);
  if (!scenario) throw new Error(`Unknown scenario ${id}.`);
  return scenario;
});

function timeOf(path: string): string | null {
  return existsSync(path) ? statSync(path).mtime.toISOString() : null;
}

const result: TauriResult = {
  status: "fail",
  owner: TAURI_OWNER,
  mode,
  render: values.render === true,
  binary: SHELL_BINARY === KEPT_SHELL ? "kept copy" : SHELL_BINARY === BUILT_SHELL ? "built" : SHELL_BINARY,
  binaryBuiltAt: timeOf(SHELL_BINARY),
  pageBuiltAt: timeOf(SHELL_PAGE_DIST),
  startedAt: new Date(started).toISOString(),
  ms: 0,
  hello: null,
  page: null,
  scenarios: [],
  pageErrors: [],
  windows: { seen: 0, visible: 0, frontChanged: false, shellWasFront: 0 },
  quit: null,
  ipc: null,
  webData: null,
  egressBlocked: [],
  error: null,
};

function save(): void {
  result.ms = Date.now() - started;
  writeFileSync(join(folder, "result.json"), `${JSON.stringify(result, null, 2)}\n`);
}

function finish(status: TauriResult["status"], error: string | null): never {
  result.status = status;
  result.error = error;
  save();
  say(`${status}${error ? `: ${error}` : ""}`);
  process.exit(0);
}

if (process.platform !== "darwin") finish("blocked", "The Tauri run reads the macOS window list: macOS only.");
if (!existsSync(SHELL_BINARY)) finish("missing", `No shell binary at ${SHELL_BINARY}.`);
if (SHELL_BINARY === BUILT_SHELL && Date.now() - statSync(BUILT_SHELL).mtimeMs > 60_000) {
  mkdirSync(dirname(KEPT_SHELL), { recursive: true });
  copyFileSync(BUILT_SHELL, KEPT_SHELL);
}
const others = processTable().filter((row) => executableName(row.command) === "codebot-tauri-shell");
if (others.length > 0) finish("blocked", `Another Tauri shell runs (pid ${others.map((row) => row.pid).join(", ")}).`);

interface WindowRow {
  onscreen: boolean;
  alpha: number;
}

async function windowsOf(pid: number): Promise<WindowRow[] | null> {
  try {
    const out = await run("/usr/bin/osascript", ["-l", "JavaScript", join(REPO, "e2e", "fixtures", "windows.jxa.js")], {
      timeout: 5_000,
      env: { ...process.env, CODEBOT_E2E_PID: String(pid) },
    });
    return JSON.parse(out.stdout.trim() || "[]");
  } catch {
    return null;
  }
}

async function lsappinfo(args: string[]): Promise<string> {
  try {
    return (await run("/usr/bin/lsappinfo", args, { timeout: 3_000 })).stdout;
  } catch {
    return "";
  }
}

const asnOf = (text: string) => /ASN:(0x[0-9a-f]+-0x[0-9a-f]+)/iu.exec(text)?.[1] ?? null;

const root = await mkdtemp(join(tmpdir(), "codebot-e2e-tauri-"));
const folders = await makeFolders(root);
const userData = join(root, "user-data");
const reports = join(root, "reports");
mkdirSync(userData, { recursive: true });
mkdirSync(reports, { recursive: true });
await writeFile(join(folders.workspace, "README.md"), "# Tauri e2e workspace\n");
const web = await startWebMock();
const telegram = await startTelegramMock();
const egress = await startEgressProxy();
const steps = await StepServer.start();
const codexLog = join(folder, "codex.jsonl");
writeFileSync(codexLog, "");
const codexLauncher = await writeCodexLauncher(folders);
const providers = await writeProviderFakes(folders, {
  claude: join(folder, "claude.jsonl"),
  acp: join(folder, "acp.jsonl"),
});
writeFileSync(providers.claudeLog, "");
writeFileSync(providers.acpLog, "");
const script = join(root, "page.js");
await writeFile(
  script,
  readFileSync(join(REPO, "e2e", "fixtures", "shell-steps.js"), "utf8")
    .replace("__E2E_STEP_ORIGIN__", steps.origin)
    .replace("__E2E_STEP_TOKEN__", steps.token),
);

const env: NodeJS.ProcessEnv = {
  PATH: `${folders.bin}:/usr/bin:/bin:/usr/sbin:/sbin`,
  HOME: folders.home,
  TMPDIR: process.env.TMPDIR,
  USER: process.env.USER,
  LOGNAME: process.env.LOGNAME,
  LANG: "en_US.UTF-8",
  CODEBOT_SHELL_TEST: "1",
  CODEBOT_SHELL_TEST_DROP_WEB_DATA: "1",
  ...(values.render ? { CODEBOT_SHELL_TEST_RENDER: "1" } : {}),
  CODEBOT_SHELL_LOG: "info",
  ...sharedTestPaths(root),
  SPIKE_MODE: mode,
  CODEBOT_TAURI_FOLDERS: folders.workspace,
  CODEBOT_USER_DATA: userData,
  SPIKE_EVAL_FILE: script,
  SPIKE_REPORT_DIR: reports,
  CODEBOT_CODEX_PATH: codexLauncher,
  CODEX_HOME: folders.codexHome,
  CODEBOT_E2E_CODEX_LOG: codexLog,
  CODEBOT_CLAUDE_PATH: providers.claude,
  CLAUDE_SECURESTORAGE_CONFIG_DIR: join(folders.home, ".claude"),
  CODEBOT_KIMI_PATH: providers.kimi,
  CODEBOT_MESSAGING_TEST_ORIGIN: telegram.origin,
  HTTP_PROXY: egress.origin,
  HTTPS_PROXY: egress.origin,
  ALL_PROXY: egress.origin,
  NO_PROXY: "127.0.0.1,localhost,::1",
  ...(chromeRoot() ? { CODEBOT_CHROME_ROOT: chromeRoot() ?? "" } : {}),
  CODEBOT_CHROME_DOWNLOAD: "0",
  CODEBOT_BROWSER_SYSTEM: "0",
  RUST_BACKTRACE: "1",
};

const shellLog = join(folder, "shell.log");
const webStores = join(userInfo().homedir, "Library", "WebKit", "codebot-tauri-shell", "WebsiteDataStore");

function storeThere(profile: string | null): boolean | null {
  if (!profile) return null;
  return [profile.toUpperCase(), profile.toLowerCase()].some((name) => existsSync(join(webStores, name)));
}

const frontBefore = asnOf(await lsappinfo(["front"]));
const logFd = openSync(shellLog, "w");
// Chrome cannot start its own sandbox inside `sandbox-exec` ("sandbox initialization failed"), so a run with
// `browser` goes without it. Then the provider runtime downloads (bun at start; `.no_proxy()`, not kept in by the
// egress proxy) are stopped before any request: their folder `<user data>/provider-runtimes/.downloads` is a file.
const command = shellCommand(SHELL_BINARY, { sandbox: !wantedIds.includes("browser") });
if (!command.sandboxed) {
  mkdirSync(join(userData, "provider-runtimes"), { recursive: true });
  writeFileSync(join(userData, "provider-runtimes", ".downloads"), "e2e: no runtime downloads in this run\n");
}
const child = spawn(command.file, command.args, {
  env,
  cwd: folders.workspace,
  stdio: ["ignore", logFd, logFd],
  detached: true,
});
closeSync(logFd);
const pid = child.pid ?? -1;
const exit: { code: string | null; at: number | null } = { code: null, at: null };
child.on("exit", (code, signal) => {
  exit.code = signal ?? `code ${code}`;
  exit.at = Date.now();
});
child.on("error", (error) => {
  exit.code ??= `spawn error: ${error.message}`;
  exit.at ??= Date.now();
});
say(
  `started pid ${pid} (mode ${mode}${values.render ? ", render" : ""}${command.sandboxed ? ", loopback-only sandbox" : ""})`,
);

const tree: ProcessInfo[] = [];
let shellAsn: string | null = null;
let watching = true;
let visibleWindow = false;

async function watch(): Promise<void> {
  while (watching && exit.at === null) {
    const front = asnOf(await lsappinfo(["front"]));
    if (front !== frontBefore) result.windows.frontChanged = true;
    shellAsn ??= asnOf(await lsappinfo(["find", `pid=${pid}`]));
    if (shellAsn && front === shellAsn) result.windows.shellWasFront += 1;
    const windows = await windowsOf(pid);
    if (windows) {
      result.windows.seen = Math.max(result.windows.seen, windows.length);
      const visible = windows.filter((row) => row.onscreen && row.alpha > 0);
      result.windows.visible = Math.max(result.windows.visible, visible.length);
      if (visible.length > 0 && !visibleWindow) {
        visibleWindow = true;
        say("a shell window can be seen: stopping at once");
        try {
          process.kill(pid, "SIGTERM");
        } catch {}
      }
    }
    for (const row of descendants(pid)) if (!tree.some((known) => known.pid === row.pid)) tree.push(row);
    await sleep(1_000);
  }
}

const watcher = watch();
const page = new TauriPage(steps, SCENARIO_LIMIT_MS);
const app: AppHandle = {
  pid,
  pageErrors: steps.pageErrors,
  options: { profileDir: userData },
  tree: () => descendants(pid),
  evaluateMain: () => Promise.reject(new Blocked("The Tauri shell has no main process to evaluate in.")),
};
const profile: FlagProfile = {
  name: "tauri",
  owner: TAURI_OWNER,
  flags: {},
  sidecars: [],
  note: `The Tauri shell (${mode} page) instead of Electron.`,
};
const state = new Map<string, string>();
const context: ScenarioContext = {
  app,
  page,
  profile,
  env,
  mocks: { web, telegram, egress },
  codexLog,
  providers,
  workspace: folders.workspace,
  state,
  note: (message) => say(message),
};

async function runScenario(scenario: Scenario): Promise<void> {
  const at = Date.now();
  say(`scenario ${scenario.id} ...`);
  const entry: ScenarioResult = { id: scenario.id, phase: scenario.phase, status: "pass", ms: 0, outcome: {} };
  if (scenario.phase !== "first") {
    entry.status = "skip";
    entry.detail = `Phase ${scenario.phase} needs a relaunch; the Tauri run has one launch.`;
    result.scenarios.push(entry);
    return;
  }
  try {
    const returned = await scenario.run(context);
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
  entry.ms = Date.now() - at;
  result.scenarios.push(entry);
  say(
    `scenario ${scenario.id}: ${entry.status} (${entry.ms} ms)${entry.detail ? ` ${entry.detail.slice(0, 300)}` : ""}`,
  );
}

async function pageState(): Promise<void> {
  const text = await page.evaluate(async () => {
    await new Promise((resolve) => setTimeout(resolve, 1_500));
    const root = document.getElementById("root");
    const probe = await window.codebot
      .getAppInfo()
      .then(() => "answered")
      .catch((error: unknown) => (error instanceof Error ? error.message : String(error)).slice(0, 200));
    return JSON.stringify({
      title: document.title,
      rootChildren: root?.childElementCount ?? 0,
      text: (document.body?.innerText ?? "").replace(/\s+/gu, " ").trim().slice(0, 400),
      groups: window.codebot ? Object.keys(window.codebot).length : 0,
      probe,
    });
  }, null);
  const parsed: TauriResult["page"] = JSON.parse(text);
  result.page = parsed;
}

async function firstAgent(): Promise<void> {
  if (state.has("agentId")) return;
  const listed = await page.evaluate(async () => {
    const agents = await window.codebot.agent.listAgents();
    return JSON.stringify(Array.isArray(agents) ? agents.map((agent) => agent.id) : []);
  }, null);
  const ids: string[] = JSON.parse(listed);
  if (ids[0]) state.set("agentId", ids[0]);
}

try {
  const hello = await steps.waitForHello(HELLO_LIMIT_MS);
  result.hello = hello;
  if (!hello)
    throw new Error(`The page did not report within ${HELLO_LIMIT_MS / 1000} s (shell ${exit.code ?? "running"}).`);
  say(`page ready after ${hello.at - started} ms (${hello.href})`);
  await pageState().catch((error: unknown) => say(`no page state: ${errorText(error)}`));
  if (mode !== "app") await firstAgent().catch((error: unknown) => say(`no agent list: ${errorText(error)}`));
  for (const scenario of chosen) {
    if (exit.at !== null || visibleWindow) break;
    await runScenario(scenario);
  }
  result.status = visibleWindow ? "fail" : "pass";
  if (visibleWindow) result.error = "A shell window could be seen.";
} catch (error) {
  result.status = "fail";
  result.error = errorText(error).slice(0, 1_500);
}

const storeSeen = storeThere(webDataFromLog(readFileSync(shellLog, "utf8")).profile);
watching = false;
await watcher;
result.pageErrors = steps.pageErrors.slice(0, 20);
await steps.stop();
const termAt = Date.now();
const known = [...tree, ...descendants(pid)].filter(
  (row, index, rows) => rows.findIndex((other) => other.pid === row.pid) === index,
);
const termSent = exit.at === null;
if (termSent) {
  try {
    process.kill(pid, "SIGTERM");
  } catch {}
}
while (exit.at === null && Date.now() - termAt < TERM_LIMIT_MS) await sleep(100);
const exitedOnTerm = termSent && exit.at !== null;
if (exit.at === null) {
  try {
    process.kill(-pid, "SIGKILL");
  } catch {}
}
await sleep(2_000);
const left = stillRunning(known);
for (const row of left) {
  try {
    process.kill(row.pid, "SIGKILL");
  } catch {}
}
result.quit = {
  exitedOnTerm,
  ms: exitedOnTerm && exit.at !== null ? exit.at - termAt : null,
  exit: exit.code,
  leftovers: left.map((row) => `${row.pid} ${row.command.slice(0, 120)}`),
};
if (left.length > 0 && result.status === "pass") {
  result.status = "fail";
  result.error = `${left.length} process(es) left after the quit.`;
}
const log = readFileSync(shellLog, "utf8");
result.ipc = ipcFromLog(log);
result.webData = { ...webDataFromLog(log), storeSeen };
result.webData.storeLeft = storeThere(result.webData.profile);
result.effects = effectsFromLog(log);
if (result.webData.storeLeft && result.status === "pass") {
  result.status = "fail";
  result.error = "The WebKit store of the run was still there after the quit (CODEBOT_SHELL_TEST_DROP_WEB_DATA=1).";
}
const leftProfile = result.webData.profile;
if (result.webData.storeLeft && leftProfile && left.length === 0) {
  for (const name of new Set([leftProfile.toUpperCase(), leftProfile.toLowerCase()]))
    await rm(join(webStores, name), { recursive: true, force: true }).catch(() => undefined);
  result.webData.cleaned = storeThere(leftProfile) === false;
}
result.egressBlocked = egress.blockedHosts();
for (const server of [web, telegram, egress]) await server.close().catch(() => undefined);
if (!values.keep) await rm(root, { recursive: true, force: true }).catch(() => undefined);
save();
say(`${result.status} in ${Math.round((Date.now() - started) / 1000)} s${result.error ? `: ${result.error}` : ""}`);
process.exit(0);
