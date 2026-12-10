import { spawnSync } from "node:child_process";
import {
  closeSync,
  existsSync,
  mkdirSync,
  openSync,
  readdirSync,
  readFileSync,
  statSync,
  writeFileSync,
} from "node:fs";
import { homedir } from "node:os";
import { dirname, join, relative, resolve } from "node:path";
import { parseArgs } from "node:util";
import { ensureElectron } from "../harness/electron-dist";
import { CACHE, E2E_OUT, HEAVY_LOCK, NODE_BIN, REPO } from "../harness/paths";
import { SHELL_BINARY } from "../harness/shell";
import { compareScreen, type ScreenComparison } from "./compare";
import { type CssItemResult, collectCss, compareCss, cssFilesUnder, cssSupportDriver } from "./css-audit";
import { runShellHost } from "./shell-host";

const HERE = import.meta.dirname;
const CHECKS = ["source", "css", "api", "media", "walk", "shell"] as const;
const DEFAULT_CHECKS = ["source", "css", "api", "media", "walk"];
type Check = (typeof CHECKS)[number];
type Host = "webkit" | "chromium";

interface Expected {
  css: Array<{ text: string; reason: string }>;
  api: Record<string, { webkit: unknown; reason: string }>;
  source: Array<{ pattern: string; file: string; reason: string }>;
  walk: {
    maxPixelShare: number;
    screens: Record<string, { maxPixelShare?: number; reason: string }>;
    ignoreLayout: Array<{ match: string; reason: string }>;
    ignoreErrors: Array<{ match: string; reason: string }>;
  };
}

interface Finding {
  check: Check;
  level: "fail" | "note";
  text: string;
}

const { values } = parseArgs({
  options: {
    dist: { type: "string" },
    build: { type: "boolean", default: false },
    checks: { type: "string", default: DEFAULT_CHECKS.join(",") },
    walk: { type: "string" },
    variant: { type: "string" },
    shell: { type: "string", default: SHELL_BINARY },
    "shell-mode": { type: "string", default: "mock" },
    "shell-velm": { type: "boolean", default: false },
    "shell-first-run": { type: "boolean", default: false },
    "run-id": { type: "string" },
    timeout: { type: "string", default: "900" },
  },
});

const runId = values["run-id"] ?? new Date().toISOString().replace(/[:.]/gu, "-");
const runDir = join(E2E_OUT, "webkit", runId);
const SHELL_DIST = join(REPO, "crates", "tauri-shell", "web", "dist");
const variant = (values.variant ?? "")
  .split(",")
  .map((part) => part.trim())
  .filter(Boolean)
  .sort();
const dist = values.dist
  ? join(process.cwd(), values.dist)
  : join(E2E_OUT, "webkit", variant.length > 0 ? `web-${variant.join("-")}` : "web-dist");
const isCheck = (name: string): name is Check => CHECKS.some((check) => check === name);
const checks = new Set<Check>();
for (const name of values.checks.split(",").map((part) => part.trim())) {
  if (!isCheck(name)) throw new Error(`Unknown check ${name}; use ${CHECKS.join(", ")}.`);
  checks.add(name);
}
const expected: Expected = JSON.parse(readFileSync(join(HERE, "expected.json"), "utf8"));
const findings: Finding[] = [];
const say = (message: string) => process.stdout.write(`[webkit] ${message}\n`);
const fail = (check: Check, text: string) => findings.push({ check, level: "fail", text });
const note = (check: Check, text: string) => findings.push({ check, level: "note", text });

function run(file: string, args: string[], log?: string, env: NodeJS.ProcessEnv = process.env): number {
  const fd = log ? openSync(log, "a") : "inherit";
  try {
    const result = spawnSync(file, args, { cwd: REPO, env, stdio: ["ignore", fd, fd] });
    if (result.error) throw result.error;
    return result.status ?? 1;
  } finally {
    if (typeof fd === "number") closeSync(fd);
  }
}

function newer(target: string, sources: string[]): boolean {
  if (!existsSync(target)) return true;
  const built = statSync(target).mtimeMs;
  return sources.some((source) => statSync(source).mtimeMs > built);
}

function ensureWebKitRunner(): string {
  const binary = join(CACHE, "webkit", "wk-runner");
  const swift = join(HERE, "wk-runner.swift");
  const plist = join(REPO, "crates", "tauri-shell", "Info.plist");
  if (newer(binary, [swift, plist])) {
    mkdirSync(dirname(binary), { recursive: true });
    say(`compiling ${relative(REPO, swift)}`);
    const args = ["-n", "19", "swiftc", "-O", swift, "-o", binary];
    args.push("-Xlinker", "-sectcreate", "-Xlinker", "__TEXT", "-Xlinker", "__info_plist", "-Xlinker", plist);
    if (run("nice", args) !== 0) throw new Error("swiftc failed");
  }
  return binary;
}

function ensureDist(): void {
  if (!values.build && existsSync(join(dist, "index.html"))) return;
  say(`building the Tauri web bundle into ${relative(REPO, dist)} (one heavy-lock call; waits for the lock)`);
  const vite = join(REPO, "node_modules", "vite", "bin", "vite.js");
  const config =
    variant.length > 0
      ? join(HERE, "vite.variant.config.ts")
      : join(REPO, "crates", "tauri-shell", "web", "vite.config.ts");
  const env = { ...process.env, CODEBOT_WEBKIT_VARIANT: variant.join(",") };
  const code = run(
    HEAVY_LOCK,
    [NODE_BIN, vite, "build", "--config", config, "--outDir", dist, "--emptyOutDir", "--logLevel", "warn"],
    undefined,
    env,
  );
  if (code !== 0 || !existsSync(join(dist, "index.html"))) throw new Error(`vite build failed (${code})`);
}

interface HostRun {
  root: string;
  page: string;
  drivers: string[];
  inits?: string[];
  out: string;
  timeout: number;
  /** Device scale for the Chromium twin; the WebKit hosts render at the screen's backing scale. */
  scale?: number;
}

let webkitRunner = "";
let electron = "";

function runHost(host: Host, options: HostRun): number {
  mkdirSync(options.out, { recursive: true });
  const args = [
    "--root",
    options.root,
    "--page",
    options.page,
    "--out",
    options.out,
    "--timeout",
    String(options.timeout),
  ];
  for (const driver of options.drivers) args.push("--driver", driver);
  for (const init of options.inits ?? []) args.push("--init", init);
  const log = join(options.out, "host.log");
  if (host === "webkit") return run("nice", ["-n", "19", webkitRunner, ...args], log);
  if (options.scale) args.push("--scale", String(options.scale));
  const env = { ...process.env, ELECTRON_DISABLE_SECURITY_WARNINGS: "true" };
  return run("nice", ["-n", "19", electron, join(HERE, "electron-host.cjs"), "--", ...args], log, env);
}

/** The scale the WebKit side rendered at: the width of its first screenshot over the 1200 px view (1 if none). */
function renderedScale(dir: string): number {
  const png = existsSync(dir) ? readdirSync(dir).find((file) => file.endsWith(".png")) : undefined;
  if (!png) return 1;
  const width = readFileSync(join(dir, png)).readUInt32BE(16);
  return Math.max(1, Math.round(width / 1200));
}

function readJson<T>(file: string): T | null {
  if (!existsSync(file)) return null;
  const parsed: T = JSON.parse(readFileSync(file, "utf8"));
  return parsed;
}

function blankRoot(): string {
  const root = join(runDir, "blank");
  mkdirSync(root, { recursive: true });
  writeFileSync(join(root, "index.html"), "<!doctype html><meta charset=utf-8><title>probe</title>\n");
  return root;
}

function bothHosts(
  check: Check,
  name: string,
  root: string,
  page: string,
  drivers: string[],
  timeout = 120,
  inits: string[] = [],
): Record<Host, string> {
  const dirs = { webkit: join(runDir, name, "webkit"), chromium: join(runDir, name, "chromium") };
  for (const host of ["webkit", "chromium"] as const) {
    const scale = host === "chromium" ? renderedScale(dirs.webkit) : undefined;
    const code = runHost(host, { root, page, drivers, inits, out: dirs[host], timeout, scale });
    if (code !== 0)
      note(check, `${host} host exited with ${code} (see ${relative(REPO, join(dirs[host], "host.log"))})`);
  }
  return dirs;
}

const SOURCE_DIRS = [
  "src/renderer/src",
  "packages/ui/src",
  "packages/i18n/src",
  "packages/contracts/src",
  "crates/tauri-shell/web/src",
];
const CHROMIUM_ONLY: Array<{ id: string; pattern: RegExp }> = [
  { id: "requestIdleCallback", pattern: /\b(request|cancel)IdleCallback\b/u },
  { id: "userAgentData", pattern: /\buserAgentData\b/u },
  {
    id: "file-system-access",
    pattern: /\b(showOpenFilePicker|showSaveFilePicker|showDirectoryPicker|getAsFileSystemHandle)\b/u,
  },
  { id: "EyeDropper", pattern: /\bEyeDropper\b/u },
  { id: "keyboard-layout", pattern: /\bnavigator\.keyboard\b|\bgetLayoutMap\b/u },
  { id: "SpeechRecognition", pattern: /\b(webkit)?SpeechRecognition\b/u },
  { id: "desktopCapturer", pattern: /\bdesktopCapturer\b/u },
  { id: "CloseWatcher", pattern: /\bCloseWatcher\b/u },
  { id: "moveBefore", pattern: /\.moveBefore\(/u },
  { id: "MediaStreamTrackProcessor", pattern: /\bMediaStreamTrack(Processor|Generator)\b/u },
  { id: "ImageDecoder", pattern: /\bImageDecoder\b/u },
  { id: "Temporal", pattern: /\bTemporal\.[A-Z]/u },
  { id: "scheduler", pattern: /\bscheduler\.(postTask|yield)\b/u },
  { id: "device-pixel-content-box", pattern: /device-pixel-content-box|devicePixelContentBoxSize/u },
  { id: "setSinkId", pattern: /\bsetSinkId\b/u },
  { id: "captureStream", pattern: /\bcaptureStream\(/u },
  { id: "request-duplex", pattern: /\bduplex\s*:/u },
  { id: "popover-hint", pattern: /popover\s*[=:]\s*["']hint["']/u },
  { id: "select-showPicker", pattern: /\.showPicker\(/u },
];

function walkFiles(dir: string, out: string[]): void {
  if (!existsSync(dir)) return;
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    if (entry.name === "node_modules" || entry.name.startsWith(".")) continue;
    const path = join(dir, entry.name);
    if (entry.isDirectory()) walkFiles(path, out);
    else if (/\.(ts|tsx|js|css)$/u.test(entry.name) && !/\.(test|stories|dom\.test)\.tsx?$/u.test(entry.name))
      out.push(path);
  }
}

function sourceCheck(): void {
  const files: string[] = [];
  for (const dir of SOURCE_DIRS) walkFiles(join(REPO, dir), files);
  const hits: Array<{ pattern: string; file: string; line: number; text: string }> = [];
  for (const file of files) {
    const rel = relative(REPO, file);
    if (rel.includes("/preview/") || rel.endsWith("setupTests.ts")) continue;
    const lines = readFileSync(file, "utf8").split("\n");
    for (const [index, line] of lines.entries()) {
      for (const { id, pattern } of CHROMIUM_ONLY) {
        if (pattern.test(line)) hits.push({ pattern: id, file: rel, line: index + 1, text: line.trim().slice(0, 140) });
      }
    }
  }
  writeFileSync(join(runDir, "source-hits.json"), `${JSON.stringify(hits, null, 2)}\n`);
  for (const hit of hits) {
    const allowed = expected.source.some((entry) => entry.pattern === hit.pattern && entry.file === hit.file);
    if (!allowed)
      fail(
        "source",
        `${hit.pattern} at ${hit.file}:${hit.line} is not in expected.json (guard it for WebKit, then list it): ${hit.text}`,
      );
  }
  for (const entry of expected.source) {
    if (!hits.some((hit) => hit.pattern === entry.pattern && hit.file === entry.file))
      note("source", `stale allowlist entry ${entry.pattern} in ${entry.file}`);
  }
  say(`source: ${files.length} files, ${hits.length} Chromium-only API uses`);
}

function cssCheck(): void {
  const root = blankRoot();
  const sets = {
    source: cssFilesUnder([join(REPO, "src/renderer/src"), join(REPO, "packages/ui/src")]),
    built: cssFilesUnder([join(dist, "assets")]),
  };
  for (const [name, files] of Object.entries(sets)) {
    const items = collectCss(files, REPO);
    const dir = join(runDir, `css-${name}`);
    mkdirSync(dir, { recursive: true });
    const driver = join(dir, "driver.js");
    writeFileSync(join(dir, "items.json"), `${JSON.stringify(items)}\n`);
    writeFileSync(driver, cssSupportDriver(items, "css-support.json"));
    const dirs = bothHosts("css", `css-${name}`, root, "index.html", [driver]);
    const results = (host: Host) =>
      readJson<{ results: CssItemResult[] }>(join(dirs[host], "css-support.json"))?.results;
    const chromium = results("chromium");
    const webkit = results("webkit");
    if (!chromium || !webkit) {
      fail("css", `css-${name}: a host wrote no results`);
      continue;
    }
    const differences = compareCss(items, chromium, webkit);
    writeFileSync(join(dir, "differences.json"), `${JSON.stringify(differences, null, 2)}\n`);
    const open = differences.filter((difference) => !difference.coveredBy);
    for (const difference of open) {
      if (expected.css.some((entry) => entry.text === difference.text)) continue;
      fail(
        "css",
        `css-${name}: WebKit rejects ${difference.kind} "${difference.text}" (${difference.where.slice(0, 3).join(", ")}) with no prefixed twin or fallback`,
      );
    }
    say(
      `css-${name}: ${files.length} files, ${items.length} items, ${differences.length} Chromium-only (${open.length} without a prefixed twin)`,
    );
  }
}

function apiCheck(): void {
  const dirs = bothHosts("api", "api", blankRoot(), "index.html", [join(HERE, "api-surface.js")]);
  type Surface = { features: Record<string, string | number | boolean | null> };
  const chromium = readJson<Surface>(join(dirs.chromium, "api-surface.json"));
  const webkit = readJson<Surface>(join(dirs.webkit, "api-surface.json"));
  if (!chromium || !webkit) {
    fail("api", "a host wrote no api-surface.json");
    return;
  }
  for (const [feature, value] of Object.entries(chromium.features)) {
    const actual = webkit.features[feature];
    if (JSON.stringify(actual) === JSON.stringify(value)) continue;
    const allowed = expected.api[feature];
    if (allowed && JSON.stringify(allowed.webkit) === JSON.stringify(actual)) continue;
    fail(
      "api",
      `${feature}: Chromium ${JSON.stringify(value)}, WebKit ${JSON.stringify(actual)} (not in expected.json)`,
    );
  }
  say(`api: ${Object.keys(chromium.features).length} features compared`);
}

function mediaCheck(): void {
  const dirs = bothHosts("media", "media", blankRoot(), "index.html", [join(HERE, "media-probe.js")]);
  type Probe = {
    cases: Array<{
      requested: string;
      mimeType?: string;
      error?: string;
      partial?: Array<{ ok: boolean }>;
      final?: { ok: boolean; seconds: number };
    }>;
  };
  const probe = readJson<Probe>(join(dirs.webkit, "media-probe.json"));
  if (!probe || probe.cases.length === 0) {
    fail("media", "WebKit recorded nothing");
    return;
  }
  for (const entry of probe.cases) {
    if (entry.error) fail("media", `${entry.requested}: ${entry.error}`);
    else if (!entry.final?.ok || entry.final.seconds < 1)
      fail("media", `${entry.requested} (${entry.mimeType}): the recording does not decode`);
    else if (entry.partial?.some((part) => !part.ok))
      fail("media", `${entry.requested} (${entry.mimeType}): a partial recording does not decode (live transcript)`);
  }
  say(`media: ${probe.cases.map((entry) => entry.mimeType ?? entry.requested).join(", ")}`);
}

interface StepRecord {
  name: string;
  ok: boolean;
  skipped?: string;
  error: string | null;
  newErrors: Array<{ kind: string; text: string }>;
}

const BENIGN_ERRORS = [/^ResizeObserver loop (completed with undelivered notifications|limit exceeded)/u];

function walkPage(mode: string): string {
  return `index.html?mode=${mode}${values.walk ? `&walk=${encodeURIComponent(values.walk)}` : ""}`;
}

const WALK_DRIVERS = [join(HERE, "walk-lib.js"), join(HERE, "walk-screens.js")];

function judgeWalk(check: Check, label: string, chromiumDir: string, otherDir: string, compareDir: string): void {
  const steps = (dir: string) => readJson<{ results: StepRecord[] }>(join(dir, "steps.json"))?.results ?? [];
  const chromium = new Map(steps(chromiumDir).map((step) => [step.name, step]));
  const otherSteps = steps(otherDir);
  if (otherSteps.length === 0) fail(check, `${label} ran no steps`);
  for (const step of otherSteps) {
    const twin = chromium.get(step.name);
    if (step.skipped) note(check, `${step.name}: skipped in ${label}: ${step.skipped}`);
    if (twin && !twin.ok && step.name.startsWith("check-"))
      fail(check, `${step.name}: fails in Chromium: ${twin.error?.split("\n")[0]}`);
    if (!step.ok && step.name.startsWith("check-")) fail(check, `${step.name}: ${step.error?.split("\n")[0]}`);
    else if (!step.ok && twin?.ok) fail(check, `${step.name}: fails in ${label} only: ${step.error?.split("\n")[0]}`);
    else if (!step.ok) note(check, `${step.name}: fails in both hosts: ${step.error?.split("\n")[0]}`);
    const known = new Set((twin?.newErrors ?? []).map((error) => error.text));
    for (const error of step.newErrors) {
      if (known.has(error.text) || BENIGN_ERRORS.some((pattern) => pattern.test(error.text))) continue;
      if (expected.walk.ignoreErrors.some((entry) => new RegExp(entry.match, "u").test(error.text))) continue;
      fail(check, `${step.name}: ${label} page error ${error.kind}: ${error.text.slice(0, 200)}`);
    }
  }
  mkdirSync(compareDir, { recursive: true });
  const screens = readdirSync(otherDir)
    .filter((file) => file.endsWith(".png") && !file.includes(".failed"))
    .map((file) => file.slice(0, -4));
  const comparisons: ScreenComparison[] = [];
  const ignored = (text: string) => expected.walk.ignoreLayout.some((entry) => text.includes(entry.match));
  for (const screen of screens) {
    if (!existsSync(join(chromiumDir, `${screen}.png`))) {
      note(check, `${screen}: no Chromium twin`);
      continue;
    }
    const comparison = compareScreen(chromiumDir, otherDir, screen, compareDir);
    comparisons.push(comparison);
    const limit = expected.walk.screens[screen]?.maxPixelShare ?? expected.walk.maxPixelShare;
    if (comparison.sizeMismatch) fail(check, `${screen}: screenshot sizes differ (${comparison.sizeMismatch})`);
    if (comparison.pixelShare > limit)
      fail(
        check,
        `${screen}: ${(comparison.pixelShare * 100).toFixed(2)}% of pixels differ (limit ${(limit * 100).toFixed(2)}%)`,
      );
    const missing = comparison.interactiveOnlyChromium.filter((name) => !ignored(name));
    if (missing.length > 0) fail(check, `${screen}: controls only Chromium shows: ${missing.slice(0, 6).join("; ")}`);
    if (comparison.relabelled.length > 0)
      note(
        check,
        `${screen}: ${comparison.relabelled.length} controls named differently (first: ${comparison.relabelled[0]})`,
      );
    const moved = comparison.moved.filter((item) => !ignored(`${item.path} ${item.text}`) && item.delta > 8);
    if (moved.length > 0)
      note(
        check,
        `${screen}: ${moved.length} elements moved more than 8 px (first: ${moved[0]?.path} ${moved[0]?.chromium} -> ${moved[0]?.webkit})`,
      );
  }
  writeFileSync(join(compareDir, "comparison.json"), `${JSON.stringify(comparisons, null, 2)}\n`);
  say(`${check}: ${otherSteps.length} steps, ${comparisons.length} screens compared`);
}

function walkCheck(): void {
  const dirs = bothHosts("walk", "walk", dist, walkPage("mock"), WALK_DRIVERS, Number(values.timeout), [
    join(HERE, "fake-tauri.js"),
  ]);
  judgeWalk("walk", "WebKit", dirs.chromium, dirs.webkit, join(runDir, "walk", "compare"));
}

const VELMD = join(homedir(), "Developer", ".cargo-target-velm", "debug", "velmd");
const NOT_IMPLEMENTED = /channel not implemented in the Rust shell: ([\w:.-]+)/u;

function judgeAppPage(dir: string): void {
  const steps = readJson<{ results: StepRecord[] }>(join(dir, "steps.json"))?.results ?? [];
  if (steps.length === 0) fail("shell", "the app page ran no steps");
  const missing = new Set<string>();
  for (const step of steps) {
    if (step.skipped) note("shell", `${step.name}: skipped: ${step.skipped}`);
    if (!step.ok) fail("shell", `${step.name}: ${step.error?.split("\n")[0]}`);
    for (const error of step.newErrors) {
      if (BENIGN_ERRORS.some((pattern) => pattern.test(error.text))) continue;
      const channel = NOT_IMPLEMENTED.exec(error.text)?.[1];
      if (channel) missing.add(channel);
      else note("shell", `${step.name}: page error ${error.kind}: ${error.text.slice(0, 240)}`);
    }
  }
  if (missing.size > 0) note("shell", `page errors from channels not implemented yet: ${[...missing].join(", ")}`);
  say(`shell: app page, ${steps.length} steps`);
}

async function shellCheck(): Promise<void> {
  const mode = values["shell-mode"];
  const app = mode === "app";
  const velmd = values["shell-velm"] ? VELMD : null;
  if (velmd && !existsSync(velmd)) fail("shell", `no velmd at ${velmd}`);
  const out = join(runDir, "shell", "tauri");
  const shell = await runShellHost({
    binary: resolve(values.shell),
    pageDist: SHELL_DIST,
    mode,
    out,
    drivers: app ? [join(HERE, "walk-lib.js"), join(HERE, "walk-app.js")] : WALK_DRIVERS,
    walk: values.walk ?? null,
    timeout: Number(values.timeout),
    ...(velmd && existsSync(velmd) ? { velmd } : {}),
    setupDone: app && !values["shell-first-run"],
  });
  say(
    `shell: ${shell.status}${shell.error ? ` (${shell.error})` : ""}; page built ${shell.pageBuiltAt}, shell built ${shell.binaryBuiltAt}`,
  );
  if (shell.status === "blocked" || shell.status === "missing") {
    note("shell", `not run: ${shell.error}`);
    return;
  }
  if (shell.pageBuiltAt && shell.binaryBuiltAt && shell.pageBuiltAt > shell.binaryBuiltAt)
    note("shell", "the page bundle is newer than the shell, which embeds the page it was built with");
  if (shell.status !== "pass") fail("shell", shell.error ?? "the shell run failed");
  const refused = (shell.ipc ?? []).filter((row) => row.notImplemented > 0).map((row) => row.channel);
  const failed = (shell.ipc ?? []).filter((row) => row.failed > 0);
  if (refused.length > 0) note("shell", `channels the shell does not implement yet: ${refused.join(", ")}`);
  for (const row of failed) note("shell", `channel ${row.channel} failed ${row.failed} time(s): ${row.message ?? ""}`);
  if (shell.egressBlocked.length > 0) note("shell", `blocked network hosts: ${shell.egressBlocked.join(", ")}`);
  const effects = Object.entries(shell.effects);
  if (effects.length > 0)
    note(
      "shell",
      `shell effects held back by the test mode: ${effects.map(([name, count]) => `${name} ${count}`).join(", ")}`,
    );
  if (app) {
    judgeAppPage(out);
    return;
  }
  const chromiumDir = join(runDir, "shell", "chromium");
  const code = runHost("chromium", {
    root: SHELL_DIST,
    page: walkPage(mode),
    drivers: WALK_DRIVERS,
    inits: [join(HERE, "fake-tauri.js")],
    out: chromiumDir,
    timeout: Number(values.timeout),
    scale: renderedScale(out),
  });
  if (code !== 0) note("shell", `chromium host exited with ${code}`);
  judgeWalk("shell", "the shell", chromiumDir, out, join(runDir, "shell", "compare"));
}

function writeSummary(): boolean {
  const failed = findings.filter((finding) => finding.level === "fail");
  const lines = [
    `# WebKit compatibility run ${runId}`,
    "",
    checks.has("shell") && checks.size === 1
      ? `Bundle: ${relative(REPO, SHELL_DIST)} (the one the shell embeds), shell ${relative(REPO, values.shell) || values.shell}, page mode ${values["shell-mode"]}`
      : `Bundle: ${relative(REPO, dist) || dist}${variant.length > 0 ? ` (variant: ${variant.join(", ")})` : ""}`,
    `Checks: ${[...checks].join(", ")}`,
    `Result: ${failed.length === 0 ? "pass" : `${failed.length} failures`}`,
    "",
  ];
  for (const check of CHECKS) {
    const own = findings.filter((finding) => finding.check === check);
    if (!checks.has(check)) continue;
    lines.push(`## ${check}`, "");
    if (own.length === 0) lines.push("- ok");
    for (const finding of own) lines.push(`- ${finding.level === "fail" ? "FAIL" : "note"}: ${finding.text}`);
    lines.push("");
  }
  writeFileSync(join(runDir, "summary.md"), `${lines.join("\n")}\n`);
  writeFileSync(
    join(runDir, "result.json"),
    `${JSON.stringify({ runId, dist, checks: [...checks], findings }, null, 2)}\n`,
  );
  return failed.length === 0;
}

if (process.platform !== "darwin") {
  say("the WebKit runner is a WKWebView host and needs macOS; nothing to do here");
  process.exit(0);
}
mkdirSync(runDir, { recursive: true });
say(`run ${runId} -> ${relative(REPO, runDir)}`);
webkitRunner = ensureWebKitRunner();
electron = await ensureElectron();
if (checks.has("walk") || checks.has("css")) ensureDist();
const steps: Record<Check, () => void | Promise<void>> = {
  source: sourceCheck,
  css: cssCheck,
  api: apiCheck,
  media: mediaCheck,
  walk: walkCheck,
  shell: shellCheck,
};
for (const check of CHECKS) {
  if (!checks.has(check)) continue;
  try {
    await steps[check]();
  } catch (error) {
    fail(check, `crashed: ${String(error instanceof Error ? error.stack : error)}`);
  }
}
const passed = writeSummary();
say(`summary: ${relative(REPO, join(runDir, "summary.md"))}`);
for (const finding of findings) say(`${finding.level === "fail" ? "FAIL" : "note"} [${finding.check}] ${finding.text}`);
process.exit(passed ? 0 : 1);
