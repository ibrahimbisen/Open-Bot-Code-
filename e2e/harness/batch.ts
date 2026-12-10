import { spawnSync } from "node:child_process";
import { existsSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { parseArgs } from "node:util";
import { splitProfileList } from "./flags";
import { NODE_BIN, REPO, TSX_CLI } from "./paths";
import { manifestPath, planPath, prepareRun, type RunPlan } from "./prepare";
import { errorText } from "./scenario";

const { values } = parseArgs({
  options: {
    "run-dir": { type: "string" },
    profiles: { type: "string" },
    prepare: { type: "boolean", default: false },
    only: { type: "string" },
    keep: { type: "boolean", default: false },
    "session-timeout-min": { type: "string", default: "25" },
    shell: { type: "boolean", default: false },
    tauri: { type: "boolean", default: false },
    "tauri-mode": { type: "string" },
    "tauri-scenarios": { type: "string" },
  },
});

const say = (message: string) => process.stdout.write(`[e2e] ${message}\n`);
const runDir = values["run-dir"];
const profiles = splitProfileList(values.profiles ?? "");
if (!runDir || (profiles.length === 0 && !values.shell && !values.tauri))
  throw new Error(
    "Usage: batch.ts --run-dir <dir> --profiles a,b [--prepare] [--only x] [--keep] [--shell] [--tauri [--tauri-mode m] [--tauri-scenarios a,b]]",
  );

if (values.prepare) {
  const plan: RunPlan = JSON.parse(readFileSync(planPath(runDir), "utf8"));
  try {
    await prepareRun(plan, runDir, say);
  } catch (error) {
    say(`preparing the run failed: ${errorText(error)}`);
    process.exit(3);
  }
}
if (profiles.length > 0 && !existsSync(manifestPath(runDir))) {
  say("no manifest.json in the run folder: nothing to run");
  process.exit(3);
}

for (const profile of profiles) {
  const args = [TSX_CLI, join(REPO, "e2e", "harness", "session.ts"), "--run-dir", runDir, "--profile", profile];
  if (values.only) args.push("--only", values.only);
  if (values.keep) args.push("--keep");
  const session = spawnSync(NODE_BIN, args, {
    cwd: REPO,
    stdio: "inherit",
    timeout: Number(values["session-timeout-min"]) * 60_000,
  });
  if (session.status !== 0) say(`session ${profile} ended with ${session.status ?? session.signal}`);
}
if (values.shell) {
  const args = [TSX_CLI, join(REPO, "e2e", "harness", "shell-session.ts"), "--run-dir", runDir];
  if (values.keep) args.push("--keep");
  const check = spawnSync(NODE_BIN, args, { cwd: REPO, stdio: "inherit", timeout: 4 * 60_000 });
  if (check.status !== 0) say(`shell check ended with ${check.status ?? check.signal}`);
}
if (values.tauri) {
  const args = [TSX_CLI, join(REPO, "e2e", "harness", "tauri-session.ts"), "--run-dir", runDir];
  if (values["tauri-mode"]) args.push("--mode", values["tauri-mode"]);
  if (values["tauri-scenarios"]) args.push("--only", values["tauri-scenarios"]);
  if (values.keep) args.push("--keep");
  const tauri = spawnSync(NODE_BIN, args, { cwd: REPO, stdio: "inherit", timeout: 20 * 60_000 });
  if (tauri.status !== 0) say(`Tauri scenarios ended with ${tauri.status ?? tauri.signal}`);
}
process.exit(0);
