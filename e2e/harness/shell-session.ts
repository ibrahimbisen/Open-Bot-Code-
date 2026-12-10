import { execFile, spawn } from "node:child_process";
import { createHash } from "node:crypto";
import { closeSync, existsSync, mkdirSync, openSync, readFileSync, statSync, writeFileSync } from "node:fs";
import { copyFile, mkdir, mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { parseArgs, promisify } from "node:util";
import { startEgressProxy } from "../mocks/egress-proxy";
import { REPO } from "./paths";
import { descendants, executableName, type ProcessInfo, processTable, stillRunning } from "./processes";
import { errorText, type Json, toJson } from "./scenario";
import {
  SHELL_BINARY,
  SHELL_OWNER,
  SHELL_PAGE_DIST,
  type ShellCheck,
  type ShellQuit,
  type ShellResult,
  type ShellSamples,
  shellCommand,
  shellFolder,
} from "./shell";

const run = promisify(execFile);
const MODE = "explorer";
const PAGE_LIMIT_MS = 90_000;
const AFTER_PAGE_MS = 2_000;
const TERM_LIMIT_MS = 10_000;

const { values } = parseArgs({
  options: {
    "run-dir": { type: "string" },
    keep: { type: "boolean", default: false },
  },
});
const runDir = values["run-dir"];
if (!runDir) throw new Error("Usage: shell-session.ts --run-dir <dir> [--keep]");
const folder = shellFolder(runDir);
mkdirSync(folder, { recursive: true });
const say = (message: string) => process.stdout.write(`[shell] ${message}\n`);
const sleep = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));
const started = Date.now();

function timeOf(path: string): string | null {
  return existsSync(path) ? new Date(statSync(path).mtimeMs).toISOString() : null;
}

function binaryInfo(): ShellResult["binary"] {
  if (!existsSync(SHELL_BINARY))
    return { path: SHELL_BINARY, builtAt: null, bytes: null, sha256: null, pageBuiltAt: timeOf(SHELL_PAGE_DIST) };
  return {
    path: SHELL_BINARY,
    builtAt: timeOf(SHELL_BINARY),
    bytes: statSync(SHELL_BINARY).size,
    sha256: createHash("sha256").update(readFileSync(SHELL_BINARY)).digest("hex"),
    pageBuiltAt: timeOf(SHELL_PAGE_DIST),
  };
}

function save(result: ShellResult): void {
  writeFileSync(join(folder, "result.json"), `${JSON.stringify(result, null, 2)}\n`);
}

const result: ShellResult = {
  status: "fail",
  owner: SHELL_OWNER,
  startedAt: new Date(started).toISOString(),
  ms: 0,
  binary: binaryInfo(),
  mode: MODE,
  checks: [],
  page: null,
  hello: null,
  samples: null,
  quit: null,
  egressBlocked: [],
  error: null,
};

function finish(status: ShellResult["status"], error: string | null = null): never {
  result.status = status;
  result.error = error;
  result.ms = Date.now() - started;
  save(result);
  say(`${status}${error ? `: ${error}` : ""}`);
  process.exit(0);
}

if (process.platform !== "darwin")
  finish("blocked", "The shell check reads LaunchServices and the window list: macOS only.");
if (!result.binary.builtAt) finish("missing", `No shell binary at ${SHELL_BINARY}.`);
const others = processTable().filter((row) => executableName(row.command) === "codebot-tauri-shell");
if (others.length > 0)
  finish(
    "blocked",
    `Another Tauri shell runs (pid ${others.map((row) => row.pid).join(", ")}); its single-instance plugin would take this start over.`,
  );

async function lsappinfo(args: string[]): Promise<string> {
  try {
    return (await run("/usr/bin/lsappinfo", args, { timeout: 3_000 })).stdout;
  } catch {
    return "";
  }
}

const asnOf = (text: string) => /ASN:(0x[0-9a-f]+-0x[0-9a-f]+)/iu.exec(text)?.[1] ?? null;
const typeOf = (text: string) => /(?:^|[^A-Za-z])type="([A-Za-z]+)"/u.exec(text)?.[1] ?? null;

interface WindowRow {
  onscreen: boolean;
  layer: number;
  alpha: number;
  bounds: Json;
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

function webkitPids(): Set<number> {
  return new Set(
    processTable()
      .filter((row) => row.command.includes("com.apple.WebKit."))
      .map((row) => row.pid),
  );
}

function field(value: Json, key: string): Json {
  return value !== null && typeof value === "object" && !Array.isArray(value) ? (value[key] ?? null) : null;
}

function readReport(dir: string, kind: string): Json {
  const path = join(dir, `${kind}.json`);
  if (!existsSync(path)) return null;
  try {
    return toJson(JSON.parse(readFileSync(path, "utf8")));
  } catch (error) {
    return { unreadable: errorText(error) };
  }
}

const root = await mkdtemp(join(tmpdir(), "codebot-e2e-shell-"));
const home = join(root, "home");
const userData = join(root, "user-data");
const workspace = join(root, "workspace");
const reports = join(root, "reports");
for (const dir of [home, userData, workspace, reports]) await mkdir(dir, { recursive: true });
await writeFile(join(workspace, "README.md"), "# Shell e2e workspace\n");
const script = join(root, "page.js");
await copyFile(join(REPO, "e2e", "fixtures", "shell-page.js"), script);
const egress = await startEgressProxy();
const env: NodeJS.ProcessEnv = {
  PATH: "/usr/bin:/bin:/usr/sbin:/sbin",
  HOME: home,
  TMPDIR: process.env.TMPDIR,
  USER: process.env.USER,
  LOGNAME: process.env.LOGNAME,
  LANG: "en_US.UTF-8",
  CODEBOT_SHELL_TEST: "1",
  CODEBOT_SHELL_LOG: "info",
  SPIKE_MODE: MODE,
  CODEBOT_TAURI_FOLDERS: workspace,
  CODEBOT_USER_DATA: userData,
  SPIKE_EVAL_FILE: script,
  SPIKE_REPORT_DIR: reports,
  HTTP_PROXY: egress.origin,
  HTTPS_PROXY: egress.origin,
  ALL_PROXY: egress.origin,
  NO_PROXY: "127.0.0.1,localhost,::1",
};

const frontBefore = asnOf(await lsappinfo(["front"]));
const webkitBefore = webkitPids();
const logFd = openSync(join(folder, "shell.log"), "w");
const spawnedAt = Date.now();
const command = shellCommand(SHELL_BINARY);
const child = spawn(command.file, command.args, {
  env,
  cwd: workspace,
  stdio: ["ignore", logFd, logFd],
  detached: true,
});
closeSync(logFd);
const pid = child.pid ?? -1;
interface ChildState {
  exit: string | null;
  exitedAt: number | null;
}
const state: ChildState = { exit: null, exitedAt: null };
child.on("exit", (code, signal) => {
  state.exit = signal ?? `code ${code}`;
  state.exitedAt = Date.now();
});
child.on("error", (error) => {
  state.exit ??= `spawn error: ${error.message}`;
  state.exitedAt ??= Date.now();
});
say(`started pid ${pid}`);

const samples: ShellSamples = {
  count: 0,
  types: [],
  shellAsnAfterMs: null,
  shellWasFront: 0,
  frontChanged: false,
  windowsSeen: 0,
  windowsOnScreen: 0,
};
const onScreen: WindowRow[] = [];
let shellAsn: string | null = null;
const tree: ProcessInfo[] = [];
const webkitNew = new Set<number>();

async function sample(withWindows: boolean): Promise<void> {
  samples.count += 1;
  const front = asnOf(await lsappinfo(["front"]));
  if (front !== frontBefore) samples.frontChanged = true;
  if (!shellAsn) {
    shellAsn = asnOf(await lsappinfo(["find", `pid=${pid}`]));
    if (shellAsn) samples.shellAsnAfterMs = Date.now() - spawnedAt;
  }
  if (shellAsn) {
    if (front === shellAsn) samples.shellWasFront += 1;
    const type = typeOf(await lsappinfo(["info", "-only", "ApplicationType", `ASN:${shellAsn}:`]));
    if (type && !samples.types.includes(type)) samples.types.push(type);
  }
  if (withWindows) {
    const windows = await windowsOf(pid);
    if (windows) {
      samples.windowsSeen = Math.max(samples.windowsSeen, windows.length);
      const visible = windows.filter((row) => row.onscreen);
      samples.windowsOnScreen = Math.max(samples.windowsOnScreen, visible.length);
      if (visible.length > 0 && onScreen.length === 0) onScreen.push(...visible);
    }
  }
  const table = processTable();
  const now = descendants(pid, table);
  for (const row of now) if (!tree.some((known) => known.pid === row.pid)) tree.push(row);
  for (const row of table)
    if (row.command.includes("com.apple.WebKit.") && !webkitBefore.has(row.pid)) webkitNew.add(row.pid);
}

const pagePath = join(reports, "e2e-page.json");
let pageAt: number | null = null;
let round = 0;
while (state.exitedAt === null && Date.now() - spawnedAt < PAGE_LIMIT_MS) {
  await sample(round % 3 === 0);
  round += 1;
  if (samples.windowsOnScreen > 0) {
    say("a shell window is on screen: stopping at once");
    break;
  }
  if (existsSync(pagePath)) {
    pageAt ??= Date.now();
    if (Date.now() - pageAt >= AFTER_PAGE_MS) break;
  }
  await sleep(300);
}
await sample(true);
const pageReady = existsSync(pagePath);
const startupMs = pageAt === null ? null : pageAt - spawnedAt;

async function stop(): Promise<ShellQuit> {
  const termAt = Date.now();
  const known = [...tree, ...descendants(pid)].filter(
    (row, index, all) => all.findIndex((other) => other.pid === row.pid) === index,
  );
  const termSent = state.exitedAt === null;
  if (termSent) {
    try {
      process.kill(pid, "SIGTERM");
    } catch {}
  }
  while (state.exitedAt === null && Date.now() - termAt < TERM_LIMIT_MS) await sleep(100);
  const exitedOnTerm = termSent && state.exitedAt !== null;
  if (state.exitedAt === null) {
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
  await sleep(1_000);
  const live = new Set(processTable().map((row) => row.pid));
  return {
    exitedOnTerm,
    ms: exitedOnTerm && state.exitedAt !== null ? state.exitedAt - termAt : null,
    exit: state.exit,
    leftovers: left.map((row) => `${row.pid} ${row.command.slice(0, 120)}`),
    webkitStarted: webkitNew.size,
    webkitLeft: [...webkitNew].filter((id) => live.has(id)).length,
  };
}

let quit: ShellQuit | null = null;
try {
  const exitedEarly = state.exitedAt !== null;
  quit = await stop();
  result.quit = quit;
  result.samples = samples;
  result.hello = readReport(reports, "e2e-hello");
  result.page = readReport(reports, "e2e-page");
  result.egressBlocked = egress.blockedHosts();
  const page = field(result.page, "data");
  const ipcValue = field(page, "ipc");
  const ipc =
    ipcValue !== null && typeof ipcValue === "object" && !Array.isArray(ipcValue) ? Object.entries(ipcValue) : [];
  const ipcOk = (name: string) => ipc.some(([key, call]) => key === name && field(call, "ok") === true);
  const listed = field(page, "entries");
  const entries = Array.isArray(listed) ? listed.filter((entry): entry is string => typeof entry === "string") : [];
  const checks: ShellCheck[] = [
    {
      id: "page",
      title: "Main page loads and runs the test script",
      ok: pageReady && !exitedEarly,
      detail: exitedEarly
        ? `The shell ended by itself (${state.exit})${pageReady ? " after the page report" : " before the page reported"}; see shell/shell.log.`
        : pageReady
          ? `page report ${startupMs} ms after the start`
          : `no page report within ${PAGE_LIMIT_MS / 1000} s (hello: ${result.hello ? "yes" : "no"})`,
    },
    {
      id: "app",
      title: "App renders (preview mock App, real explorer group)",
      ok: field(page, "rendered") === true,
      detail: `rendered ${String(field(page, "rendered"))}, #root children ${String(field(page, "rootChildren"))}, agents ${String(field(page, "agents"))}`,
    },
    {
      id: "ipc",
      title: "IPC to the in-process Rust core (spike:ping, explorer.roots, explorer.list)",
      ok:
        field(page, "pong") === "e2e" &&
        ipcOk("explorer.roots") &&
        ipcOk("explorer.list") &&
        entries.includes("README.md"),
      detail: ipc
        .map(
          ([name, call]) => `${name} ${field(call, "ok") === true ? "ok" : `failed (${String(field(call, "error"))})`}`,
        )
        .concat([`entries: ${entries.join(", ") || "none"}`])
        .join("; "),
    },
    {
      id: "dock",
      title: "No Dock icon (LaunchServices type UIElement)",
      ok: samples.types.length > 0 && samples.types.every((type) => type === "UIElement" || type === "BackgroundOnly"),
      detail: `types seen: ${samples.types.join(", ") || "none (the app never checked in)"}; checked in after ${samples.shellAsnAfterMs ?? "-"} ms; ${samples.count} samples`,
    },
    {
      id: "focus",
      title: "Never the active app, page without focus",
      ok: samples.shellAsnAfterMs !== null && samples.shellWasFront === 0 && field(page, "focus") === false,
      detail: `front app was the shell in ${samples.shellWasFront} of ${samples.count} samples; document.hasFocus() ${String(field(page, "focus"))}; the front app changed during the run: ${samples.frontChanged}`,
    },
    {
      id: "windows",
      title: "No window on screen",
      ok: samples.windowsOnScreen === 0 && samples.windowsSeen > 0,
      detail: `windows of the shell: up to ${samples.windowsSeen}, on screen: up to ${samples.windowsOnScreen}${onScreen.length > 0 ? ` ${JSON.stringify(onScreen.slice(0, 2))}` : ""}`,
    },
    {
      id: "quit",
      title: "SIGTERM ends the shell, nothing left over",
      ok: (quit.exitedOnTerm || exitedEarly) && quit.leftovers.length === 0,
      detail: `exit ${quit.exit ?? "none"} ${quit.ms ?? "-"} ms after SIGTERM; leftovers: ${quit.leftovers.join("; ") || "none"}; WebKit processes started ${quit.webkitStarted}, still running 3 s later ${quit.webkitLeft}`,
    },
  ];
  result.checks = checks;
  result.status = checks.every((check) => check.ok) ? "pass" : "fail";
} catch (error) {
  result.error = errorText(error);
  result.status = "fail";
  if (!quit) result.quit = await stop().catch(() => null);
} finally {
  await egress.close().catch(() => undefined);
  if (values.keep) say(`kept ${root}`);
  else await rm(root, { recursive: true, force: true, maxRetries: 3 }).catch(() => undefined);
}
result.ms = Date.now() - started;
save(result);
for (const check of result.checks) say(`${check.ok ? "ok  " : "FAIL"} ${check.title}: ${check.detail}`);
say(`${result.status} in ${Math.round(result.ms / 1000)} s`);
process.exit(0);
