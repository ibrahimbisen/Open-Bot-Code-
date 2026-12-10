import { spawnSync } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { parseArgs } from "node:util";
import { ensureElectron } from "./harness/electron-dist";
import { PROFILES, profileByName, splitProfileList } from "./harness/flags";
import { HEAVY_LOCK, NODE_BIN, REPO, runFolder, TSX_CLI } from "./harness/paths";
import { manifestPath, planPath, type RunPlan } from "./harness/prepare";
import { profileNamesIn, runPassed, tauriPassed, writeSummary } from "./harness/summary";
import { TAURI_SCENARIOS } from "./harness/tauri";

const DEFAULT_PROFILES = PROFILES.filter((profile) => !profile.optional).map((profile) => profile.name);

const { values } = parseArgs({
  options: {
    profiles: { type: "string" },
    only: { type: "string" },
    "build-rust": { type: "boolean", default: true },
    "no-build-rust": { type: "boolean", default: false },
    "no-build-app": { type: "boolean", default: false },
    keep: { type: "boolean", default: false },
    "run-id": { type: "string" },
    "session-timeout-min": { type: "string", default: "25" },
    batch: { type: "string", default: "0" },
    summarize: { type: "boolean", default: false },
    "no-baseline": { type: "boolean", default: false },
    "no-shell": { type: "boolean", default: false },
    "shell-only": { type: "boolean", default: false },
    "no-tauri": { type: "boolean", default: false },
    "tauri-only": { type: "boolean", default: false },
    "tauri-mode": { type: "string" },
    "tauri-scenarios": { type: "string" },
    "tauri-baseline": { type: "string", default: "off" },
  },
});

const tauriBaseline = values["tauri-baseline"];
if (tauriBaseline !== "none") profileByName(tauriBaseline);

// W-15 (REVIEW-PORT, 2026-12-10 03:48): with a Rust flag the Electron app gives its sidecar `--system-key-store`, which
// opens the person's real Keychain item. On the OBC-Finish Mac only the flags-off Electron runs, until CORE3's fix is
// in and checked (then set CODEBOT_E2E_RUST_PROFILES_OK=1).
if (process.env.OBC && process.env.CODEBOT_E2E_RUST_PROFILES_OK !== "1" && !values.summarize && !values["shell-only"]) {
  const asked = values["tauri-only"]
    ? [tauriBaseline]
    : values.profiles
      ? splitProfileList(values.profiles)
      : DEFAULT_PROFILES;
  const rust = asked.filter((name) => name !== "off" && name !== "none");
  if (rust.length > 0)
    throw new Error(`W-15: no Rust-flag Electron profile on this Mac yet (asked: ${rust.join(", ")}). Use off.`);
}

function tauriArgs(): string[] {
  if (values["no-tauri"]) return [];
  const only = values.only ? new Set(values.only.split(",").map((part) => part.trim())) : null;
  const ids = values["tauri-scenarios"]
    ? values["tauri-scenarios"]
        .split(",")
        .map((part) => part.trim())
        .filter(Boolean)
    : TAURI_SCENARIOS.filter((id) => only === null || only.has(id));
  if (ids.length === 0) return [];
  const args = ["--tauri", "--tauri-scenarios", ids.join(","), "--tauri-baseline", tauriBaseline];
  if (values["tauri-mode"]) args.push("--tauri-mode", values["tauri-mode"]);
  return args;
}

function builtAtOf(runDir: string): string | null {
  if (!existsSync(manifestPath(runDir))) return null;
  const manifest: { appBuild?: { builtAt?: string } } = JSON.parse(readFileSync(manifestPath(runDir), "utf8"));
  return manifest.appBuild?.builtAt ?? null;
}

if (values.summarize) {
  const id = values["run-id"];
  if (!id) throw new Error("--summarize needs --run-id <id> of an earlier run.");
  const dir = runFolder(id);
  const summary = writeSummary(dir, id, profileNamesIn(dir), builtAtOf(dir));
  process.stdout.write(`[e2e] summary: ${join(dir, "summary.md")}\n`);
  process.exit(runPassed(summary) ? 0 : 1);
}

if (values["tauri-only"]) {
  const runId = values["run-id"] ?? new Date().toISOString().replace(/[:.]/gu, "-");
  const runDir = runFolder(runId);
  mkdirSync(runDir, { recursive: true });
  process.stdout.write(
    `[e2e] run ${runId} -> ${runDir}\n[e2e] scenarios on the Tauri shell only (one heavy-lock call) ...\n`,
  );
  const extra = tauriArgs();
  if (extra.length === 0) throw new Error("No Tauri scenario chosen (--tauri-scenarios, --only).");
  const args = [NODE_BIN, TSX_CLI, join(REPO, "e2e", "harness", "batch.ts"), "--run-dir", runDir, ...extra];
  if (tauriBaseline !== "none") {
    const plan: RunPlan = {
      runId,
      electron: await ensureElectron(),
      profiles: [tauriBaseline],
      buildRust: tauriBaseline !== "off" && values["build-rust"] && !values["no-build-rust"],
      buildApp: !values["no-build-app"],
    };
    writeFileSync(planPath(runDir), `${JSON.stringify(plan, null, 2)}\n`);
    args.push("--prepare");
  }
  if (values.keep) args.push("--keep");
  const call = spawnSync(HEAVY_LOCK, args, { cwd: REPO, stdio: "inherit" });
  const summary = writeSummary(runDir, runId, profileNamesIn(runDir), builtAtOf(runDir));
  const tauriRan = summary.tauri && summary.tauri.status !== "missing" && summary.tauri.status !== "blocked";
  process.exit(call.status !== 0 || !tauriRan ? 2 : tauriPassed(summary) ? 0 : 1);
}

if (values["shell-only"]) {
  const runId = values["run-id"] ?? new Date().toISOString().replace(/[:.]/gu, "-");
  const runDir = runFolder(runId);
  mkdirSync(runDir, { recursive: true });
  process.stdout.write(`[e2e] run ${runId} -> ${runDir}\n[e2e] Tauri shell check only (one heavy-lock call) ...\n`);
  const args = [NODE_BIN, TSX_CLI, join(REPO, "e2e", "harness", "batch.ts"), "--run-dir", runDir, "--shell"];
  if (values.keep) args.push("--keep");
  const call = spawnSync(HEAVY_LOCK, args, { cwd: REPO, stdio: "inherit" });
  const summary = writeSummary(runDir, runId, profileNamesIn(runDir), builtAtOf(runDir));
  process.exit(call.status !== 0 || !summary.shell ? 2 : summary.shell.status === "fail" ? 1 : 0);
}

const names = values.profiles ? splitProfileList(values.profiles) : DEFAULT_PROFILES;
const baselineKept =
  values["no-baseline"] &&
  values["run-id"] !== undefined &&
  existsSync(join(runFolder(values["run-id"]), "profiles", "off", "result.json"));
if (!names.includes("off") && !baselineKept) names.unshift("off");
for (const name of names) profileByName(name);
const runId = values["run-id"] ?? new Date().toISOString().replace(/[:.]/gu, "-");
const runDir = runFolder(runId);
mkdirSync(runDir, { recursive: true });
const say = (message: string) => process.stdout.write(`[e2e] ${message}\n`);

say(`run ${runId} -> ${runDir}`);
say(`profiles: ${names.join(", ")}`);
const electron = await ensureElectron();
say(`electron ${electron}`);

const plan: RunPlan = {
  runId,
  electron,
  profiles: names,
  buildRust: values["build-rust"] && !values["no-build-rust"],
  buildApp: !values["no-build-app"],
};
writeFileSync(planPath(runDir), `${JSON.stringify(plan, null, 2)}\n`);

let incomplete = false;
const batchSize = Number(values.batch) > 0 ? Number(values.batch) : names.length;
const batches: string[][] = [];
for (let index = 0; index < names.length; index += batchSize) batches.push(names.slice(index, index + batchSize));
for (const [index, batch] of batches.entries()) {
  const first = index === 0;
  say(`${first ? "build, then " : ""}sessions ${batch.join(", ")} (one heavy-lock call; waits for the lock) ...`);
  const args = [
    NODE_BIN,
    TSX_CLI,
    join(REPO, "e2e", "harness", "batch.ts"),
    "--run-dir",
    runDir,
    "--profiles",
    batch.join(","),
    "--session-timeout-min",
    values["session-timeout-min"],
  ];
  if (first) args.push("--prepare");
  if (index === batches.length - 1 && !values["no-shell"]) args.push("--shell");
  if (index === batches.length - 1) args.push(...tauriArgs());
  if (values.only) args.push("--only", values.only);
  if (values.keep) args.push("--keep");
  const call = spawnSync(HEAVY_LOCK, args, { cwd: REPO, stdio: "inherit" });
  if (first && call.status === 3) {
    say("the run could not be prepared; no session ran");
    incomplete = true;
    break;
  }
  if (call.status !== 0) {
    say(
      `the heavy-lock call ended with ${call.signal ?? `exit code ${call.status}`}; the summary marks what is missing`,
    );
    incomplete = true;
  }
}

const summaryNames = [...new Set(["off", ...names, ...profileNamesIn(runDir)])];
const summary = writeSummary(runDir, runId, summaryNames, builtAtOf(runDir));
say(`summary: ${join(runDir, "summary.md")}`);
process.exit(incomplete ? 2 : runPassed(summary) ? 0 : 1);
