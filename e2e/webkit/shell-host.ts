import { execFile, spawn } from "node:child_process";
import { randomUUID } from "node:crypto";
import {
  appendFileSync,
  chmodSync,
  closeSync,
  copyFileSync,
  existsSync,
  mkdirSync,
  openSync,
  readFileSync,
  statSync,
  writeFileSync,
} from "node:fs";
import { mkdtemp, rm } from "node:fs/promises";
import { createServer, type IncomingMessage, type ServerResponse } from "node:http";
import { tmpdir, userInfo } from "node:os";
import { basename, join } from "node:path";
import { promisify } from "node:util";
import { REPO } from "../harness/paths";
import { descendants, executableName, type ProcessInfo, processTable, stillRunning } from "../harness/processes";
import { ipcFromLog, type TauriIpcChannel, type TauriWebData, webDataFromLog } from "../harness/tauri";
import { startEgressProxy } from "../mocks/egress-proxy";

const run = promisify(execFile);
const sleep = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));
const TERM_LIMIT_MS = 10_000;
export const PICKED_COLOUR = "#336699";

export interface ShellHostOptions {
  binary: string;
  pageDist: string;
  mode: string;
  out: string;
  drivers: string[];
  walk: string | null;
  timeout: number;
  velmd?: string;
  /** The first run is done in the run's data folder (`codebot-setup-v2.json`), so the app opens its workspace. */
  setupDone?: boolean;
}

export interface ShellHostResult {
  status: "pass" | "fail" | "blocked" | "missing";
  error: string | null;
  mode: string;
  binaryBuiltAt: string | null;
  pageBuiltAt: string | null;
  doneCode: number | null;
  exit: string | null;
  exitedOnTerm: boolean;
  windows: { seen: number; visible: number; shellWasFront: number };
  leftovers: string[];
  ipc: TauriIpcChannel[] | null;
  webData: TauriWebData | null;
  egressBlocked: string[];
  effects: Record<string, number>;
}

interface EffectLine {
  effect?: string;
}

export function effectsFromLog(text: string): Record<string, number> {
  const effects: Record<string, number> = {};
  for (const line of text.split("\n")) {
    const at = line.indexOf("[shell-effect] ");
    if (at < 0) continue;
    try {
      const parsed: EffectLine | null = JSON.parse(line.slice(at + 15));
      const effect = typeof parsed?.effect === "string" ? parsed.effect : "unknown";
      effects[effect] = (effects[effect] ?? 0) + 1;
    } catch {
      effects.unreadable = (effects.unreadable ?? 0) + 1;
    }
  }
  return effects;
}

interface WindowRow {
  onscreen: boolean;
  alpha: number;
}

function timeOf(path: string): string | null {
  return existsSync(path) ? statSync(path).mtime.toISOString() : null;
}

function plainName(name: unknown): string | null {
  if (typeof name !== "string") return null;
  const only = basename(name);
  return only === name && /^[A-Za-z0-9._-]{1,160}$/u.test(only) ? only : null;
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

function readBody(request: IncomingMessage): Promise<string> {
  return new Promise((resolve, reject) => {
    const chunks: Buffer[] = [];
    request.on("data", (chunk: Buffer) => chunks.push(chunk));
    request.on("end", () => resolve(Buffer.concat(chunks).toString("utf8")));
    request.on("error", reject);
  });
}

interface PageCall {
  cmd?: string;
  name?: string;
  text?: string;
  code?: number;
}

export async function runShellHost(options: ShellHostOptions): Promise<ShellHostResult> {
  mkdirSync(options.out, { recursive: true });
  const hostLog = join(options.out, "host.log");
  writeFileSync(hostLog, "");
  const log = (text: string) => appendFileSync(hostLog, `${text}\n`);
  const result: ShellHostResult = {
    status: "fail",
    error: null,
    mode: options.mode,
    binaryBuiltAt: timeOf(options.binary),
    pageBuiltAt: timeOf(join(options.pageDist, "index.html")),
    doneCode: null,
    exit: null,
    exitedOnTerm: false,
    windows: { seen: 0, visible: 0, shellWasFront: 0 },
    leftovers: [],
    ipc: null,
    webData: null,
    egressBlocked: [],
    effects: {},
  };
  if (process.platform !== "darwin") return { ...result, status: "blocked", error: "The shell host is macOS only." };
  if (!existsSync(options.binary)) return { ...result, status: "missing", error: `No shell at ${options.binary}.` };
  const others = processTable().filter((row) => executableName(row.command) === "codebot-tauri-shell");
  if (others.length > 0)
    return {
      ...result,
      status: "blocked",
      error: `Another Tauri shell runs (pid ${others.map((row) => row.pid).join(", ")}); the shell is single-instance.`,
    };

  const root = await mkdtemp(join(tmpdir(), "codebot-webkit-shell-"));
  const home = join(root, "home");
  const userData = join(root, "user-data");
  const workspace = join(root, "workspace");
  const drop = join(root, "drop");
  const saves = join(root, "saves");
  for (const dir of [home, userData, workspace, saves, join(drop, "project")]) mkdirSync(dir, { recursive: true });
  const velm: Record<string, string> = {};
  if (options.velmd) {
    const velmd = join(root, "velmd");
    copyFileSync(options.velmd, velmd);
    chmodSync(velmd, 0o755);
    Object.assign(velm, { CODEBOT_VELM: "1", CODEBOT_VELMD_PATH: velmd });
  }
  if (options.setupDone) {
    // The file of Electron's `writeSetupState` (src/main/setup-store.ts); the Rust core reads the same file.
    const setup = { version: 2, preferredProvider: "codex", completedAt: new Date().toISOString() };
    writeFileSync(join(userData, "codebot-setup-v2.json"), `${JSON.stringify(setup)}\n`);
  }
  writeFileSync(join(drop, "project", "README.md"), "# dropped folder\n");
  writeFileSync(join(drop, "notes.md"), "# dropped file\n");
  const token = randomUUID();
  let finished: (code: number) => void = () => undefined;
  const done = new Promise<number>((resolve) => {
    finished = resolve;
  });
  const reply = (response: ServerResponse, status: number, body: unknown = null) => {
    response.writeHead(status, {
      "access-control-allow-origin": "*",
      "access-control-allow-headers": "content-type, x-walk-token",
      "access-control-allow-methods": "POST, OPTIONS",
      "cache-control": "no-store",
      "content-type": "application/json",
    });
    response.end(JSON.stringify(body));
  };
  const handle = async (request: IncomingMessage, response: ServerResponse) => {
    if (request.method === "OPTIONS") return reply(response, 204);
    if (request.headers["x-walk-token"] !== token || request.method !== "POST" || request.url !== "/call")
      return reply(response, 403);
    const parsed: PageCall | null = JSON.parse(await readBody(request));
    if (typeof parsed !== "object" || parsed === null) return reply(response, 400);
    switch (parsed.cmd) {
      case "write": {
        const name = plainName(parsed.name);
        if (!name) return reply(response, 400);
        writeFileSync(join(options.out, name), String(parsed.text ?? ""));
        return reply(response, 200, name);
      }
      case "log":
        log(`[page] ${String(parsed.text ?? "")}`);
        return reply(response, 200, true);
      case "done":
        log(`done ${String(parsed.code ?? 0)}`);
        finished(Number(parsed.code ?? 0));
        return reply(response, 200, true);
      default:
        return reply(response, 200, { unsupported: `${String(parsed.cmd)} is not available in the shell host` });
    }
  };
  const server = createServer((request, response) => {
    handle(request, response).catch(() => reply(response, 500));
  });
  await new Promise<void>((resolve, reject) => {
    server.once("error", reject);
    server.listen(0, "127.0.0.1", () => resolve());
  });
  const address = server.address();
  if (address === null || typeof address === "string") throw new Error("The walk server has no port.");
  const settings = {
    origin: `http://127.0.0.1:${address.port}`,
    token,
    walk: options.walk,
    dropPaths: [join(drop, "project"), join(drop, "notes.md")],
  };
  const script = join(root, "walk.js");
  writeFileSync(
    script,
    [
      readFileSync(join(import.meta.dirname, "shell-runner.js"), "utf8").replace(
        "__WALK_SETTINGS__",
        encodeURIComponent(JSON.stringify(settings)),
      ),
      ...options.drivers.map((driver) => readFileSync(driver, "utf8")),
    ].join("\n;\n"),
  );
  const egress = await startEgressProxy();
  const env: NodeJS.ProcessEnv = {
    PATH: "/usr/bin:/bin:/usr/sbin:/sbin",
    HOME: home,
    TMPDIR: process.env.TMPDIR,
    USER: process.env.USER,
    LOGNAME: process.env.LOGNAME,
    LANG: "en_US.UTF-8",
    CODEBOT_SHELL_TEST: "1",
    CODEBOT_SHELL_TEST_RENDER: "1",
    CODEBOT_SHELL_TEST_DROP_WEB_DATA: "1",
    CODEBOT_SHELL_TEST_PICK_COLOR: PICKED_COLOUR,
    CODEBOT_SHELL_TEST_SAVE_DIR: saves,
    CODEBOT_SHELL_TEST_OPEN_PATHS: join(drop, "project"),
    CODEBOT_SHELL_LOG: "info",
    SPIKE_MODE: options.mode,
    SPIKE_EVAL_FILE: script,
    SPIKE_REPORT_DIR: options.out,
    CODEBOT_USER_DATA: userData,
    CODEBOT_TAURI_FOLDERS: workspace,
    HTTP_PROXY: egress.origin,
    HTTPS_PROXY: egress.origin,
    ALL_PROXY: egress.origin,
    NO_PROXY: "127.0.0.1,localhost,::1",
    RUST_BACKTRACE: "1",
    ...velm,
  };
  const shellLog = join(options.out, "shell.log");
  const webStores = join(userInfo().homedir, "Library", "WebKit", "codebot-tauri-shell", "WebsiteDataStore");
  const storeThere = (profile: string | null) =>
    profile === null
      ? null
      : [profile.toUpperCase(), profile.toLowerCase()].some((name) => existsSync(join(webStores, name)));
  const logFd = openSync(shellLog, "w");
  const child = spawn(options.binary, [], { env, cwd: workspace, stdio: ["ignore", logFd, logFd], detached: true });
  closeSync(logFd);
  const pid = child.pid ?? -1;
  const exit: { code: string | null; at: number | null } = { code: null, at: null };
  const exited = new Promise<void>((resolve) => {
    child.on("exit", (code, signal) => {
      exit.code = signal ?? `code ${code}`;
      exit.at = Date.now();
      resolve();
    });
    child.on("error", (error) => {
      exit.code ??= `spawn error: ${error.message}`;
      exit.at ??= Date.now();
      resolve();
    });
  });
  log(`shell pid ${pid}, mode ${options.mode}, page ${result.pageBuiltAt}, binary ${result.binaryBuiltAt}`);
  const tree: ProcessInfo[] = [];
  let watching = true;
  let shellAsn: string | null = null;
  const watcher = (async () => {
    while (watching && exit.at === null) {
      shellAsn ??= asnOf(await lsappinfo(["find", `pid=${pid}`]));
      if (shellAsn && asnOf(await lsappinfo(["front"])) === shellAsn) result.windows.shellWasFront += 1;
      const windows = await windowsOf(pid);
      if (windows) {
        result.windows.seen = Math.max(result.windows.seen, windows.length);
        const visible = windows.filter((row) => row.onscreen && row.alpha > 0);
        result.windows.visible = Math.max(result.windows.visible, visible.length);
        if (visible.length > 0) {
          log("a shell window can be seen: stopping at once");
          finished(-2);
          break;
        }
      }
      for (const row of descendants(pid)) if (!tree.some((known) => known.pid === row.pid)) tree.push(row);
      await sleep(1_000);
    }
  })();
  const timer = setTimeout(() => finished(-1), options.timeout * 1000);
  result.doneCode = await Promise.race([done, exited.then(() => -3)]);
  clearTimeout(timer);
  const storeSeen = storeThere(webDataFromLog(readFileSync(shellLog, "utf8")).profile);
  watching = false;
  await watcher;
  const known = [...tree, ...descendants(pid)].filter(
    (row, index, rows) => rows.findIndex((other) => other.pid === row.pid) === index,
  );
  const termAt = Date.now();
  const termSent = exit.at === null;
  if (termSent) {
    try {
      process.kill(pid, "SIGTERM");
    } catch {}
  }
  while (exit.at === null && Date.now() - termAt < TERM_LIMIT_MS) await sleep(100);
  result.exitedOnTerm = termSent && exit.at !== null;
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
  result.leftovers = left.map((row) => `${row.pid} ${row.command.slice(0, 120)}`);
  result.exit = exit.code;
  const text = readFileSync(shellLog, "utf8");
  result.ipc = ipcFromLog(text);
  result.webData = { ...webDataFromLog(text), storeSeen };
  result.webData.storeLeft = storeThere(result.webData.profile);
  result.egressBlocked = egress.blockedHosts();
  result.effects = effectsFromLog(text);
  await egress.close().catch(() => undefined);
  await new Promise<void>((resolve) => server.close(() => resolve()));
  await rm(root, { recursive: true, force: true }).catch(() => undefined);
  const problems = [
    result.doneCode === -1 ? `the walk did not finish within ${options.timeout} s` : null,
    result.doneCode === -2 ? "a shell window could be seen" : null,
    result.doneCode === -3 ? `the shell ended during the walk (${exit.code})` : null,
    result.leftovers.length > 0 ? `${result.leftovers.length} process(es) left after the quit` : null,
    result.webData.storeLeft ? "the WebKit store of the run was still there after the quit" : null,
  ].filter((problem) => problem !== null);
  result.status = problems.length === 0 ? "pass" : "fail";
  result.error = problems.length === 0 ? null : problems.join("; ");
  writeFileSync(join(options.out, "shell-result.json"), `${JSON.stringify(result, null, 2)}\n`);
  return result;
}
