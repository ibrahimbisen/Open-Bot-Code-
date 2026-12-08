import { spawn } from "node:child_process";
import { appendFileSync, createWriteStream, mkdirSync, mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { parseArgs } from "node:util";
import { CI_E2E_GROUPS, type CiE2eEntry, type CiE2eGroup } from "./ci-e2e-suites";

const USAGE = `Usage: bun scripts/ci-e2e.ts --matrix [--only=<names>]
       bun scripts/ci-e2e.ts --group=<name> [--shard=<n>/<total>] [--only=<names>]
       bun scripts/ci-e2e.ts --list

Runs the E2E scripts of scripts/ci-e2e-suites.ts in CI. --matrix prints the GitHub Actions matrix of
the groups that hold a selected script. --group runs the selected scripts of one group shard, each with
its own home folder, and writes .codebot-build/ci-e2e/<group>-<shard>/summary.json and one log per
script. --only takes names separated by commas or spaces; "all" or nothing selects every script.`;

const ROOT = resolve(import.meta.dirname, "..");
const OUT = resolve(ROOT, ".codebot-build/ci-e2e");
const DEFAULT_TIMEOUT_MINUTES = 15;
const STOP_GRACE_MS = 10_000;
const STORYBOOK_START_MS = 600_000;
const WARM_UP_STORY = "conversation-conversation--search-in-60-messages";

type EntryStatus = "passed" | "failed" | "known failure";

interface EntryResult {
  name: string;
  status: EntryStatus;
  knownFailure: string | null;
  exitCode: number | null;
  signal: string | null;
  timedOut: boolean;
  seconds: number;
  log: string;
}

const parsed = parseArgs({
  options: {
    matrix: { type: "boolean" },
    list: { type: "boolean" },
    group: { type: "string" },
    shard: { type: "string" },
    only: { type: "string" },
    help: { type: "boolean", short: "h" },
  },
});
if (parsed.values.help) {
  process.stdout.write(`${USAGE}\n`);
  process.exit(0);
}

function selectedNames(only: string | undefined): Set<string> | null {
  const names = (only ?? "").split(/[\s,]+/u).filter((name) => name.length > 0);
  if (names.length === 0 || names.includes("all")) return null;
  const known = new Set(CI_E2E_GROUPS.flatMap((group) => group.entries.map((entry) => entry.name)));
  const unknown = names.filter((name) => !known.has(name) && !CI_E2E_GROUPS.some((group) => group.name === name));
  if (unknown.length > 0) throw new Error(`Unknown E2E names: ${unknown.join(", ")}. Run --list for the names.`);
  return new Set(
    names.flatMap(
      (name) => CI_E2E_GROUPS.find((group) => group.name === name)?.entries.map((entry) => entry.name) ?? [name],
    ),
  );
}

function shardEntries(group: CiE2eGroup, shard: number, selected: Set<string> | null): CiE2eEntry[] {
  return group.entries.filter(
    (entry, index) => index % group.shards === shard - 1 && (!selected || selected.has(entry.name)),
  );
}

function matrix(selected: Set<string> | null) {
  return CI_E2E_GROUPS.flatMap((group) =>
    Array.from({ length: group.shards }, (_, index) => index + 1)
      .filter((shard) => shardEntries(group, shard, selected).length > 0)
      .map((shard) => ({
        group: group.name,
        shard,
        shards: group.shards,
        runner: group.runner,
        label: group.shards > 1 ? `${group.name} ${shard}/${group.shards}` : group.name,
      })),
  );
}

function parseShard(value: string | undefined, group: CiE2eGroup): number {
  if (value === undefined) return 1;
  const match = /^(\d+)\/(\d+)$/u.exec(value);
  const shard = Number(match?.[1]);
  if (!match || Number(match[2]) !== group.shards || shard < 1 || shard > group.shards)
    throw new Error(`--shard must be <n>/${group.shards} for the group ${group.name}.`);
  return shard;
}

function isolatedEnvironment(entry: CiE2eEntry): NodeJS.ProcessEnv {
  const home = mkdtempSync(join(tmpdir(), `codebot-ci-e2e-${entry.name.replace(/[^a-z0-9-]/giu, "-")}-`));
  mkdirSync(join(home, ".config"), { recursive: true });
  writeFileSync(
    join(home, ".gitconfig"),
    "[user]\n\tname = CodeBot CI\n\temail = ci@codebot.invalid\n[init]\n\tdefaultBranch = main\n[commit]\n\tgpgsign = false\n",
  );
  return {
    ...process.env,
    HOME: home,
    XDG_CONFIG_HOME: join(home, ".config"),
    XDG_CACHE_HOME: join(home, ".cache"),
    XDG_DATA_HOME: join(home, ".local", "share"),
    CODEBOT_DEV_REGISTRY_DIR: join(home, "dev-registry"),
    ...entry.env,
  };
}

function stopGroup(pid: number | undefined, signal: NodeJS.Signals): void {
  if (pid === undefined) return;
  try {
    process.kill(-pid, signal);
  } catch {}
}

function runCommand(
  args: string[],
  environment: NodeJS.ProcessEnv,
  log: NodeJS.WritableStream,
  timeoutMs: number,
): Promise<{ exitCode: number | null; signal: string | null; timedOut: boolean }> {
  return new Promise((done) => {
    const child = spawn(process.execPath, args, {
      cwd: ROOT,
      env: environment,
      stdio: ["ignore", "pipe", "pipe"],
      detached: process.platform !== "win32",
    });
    let timedOut = false;
    const timer = setTimeout(() => {
      timedOut = true;
      stopGroup(child.pid, "SIGTERM");
      setTimeout(() => stopGroup(child.pid, "SIGKILL"), STOP_GRACE_MS).unref();
    }, timeoutMs);
    for (const stream of [child.stdout, child.stderr]) {
      stream.on("data", (chunk: Buffer) => {
        process.stdout.write(chunk);
        log.write(chunk);
      });
    }
    child.on("close", (exitCode, signal) => {
      clearTimeout(timer);
      stopGroup(child.pid, "SIGTERM");
      setTimeout(() => stopGroup(child.pid, "SIGKILL"), STOP_GRACE_MS).unref();
      done({ exitCode, signal, timedOut });
    });
  });
}

async function runEntry(entry: CiE2eEntry, replacements: Record<string, string>, logs: string): Promise<EntryResult> {
  const logPath = join(logs, `${entry.name.replace(/[^a-z0-9-]/giu, "-")}.log`);
  const log = createWriteStream(logPath);
  const environment = isolatedEnvironment(entry);
  const timeoutMs = (entry.timeoutMinutes ?? DEFAULT_TIMEOUT_MINUTES) * 60_000;
  const fill = (value: string) =>
    Object.entries(replacements).reduce((text, [key, replacement]) => text.replaceAll(`{${key}}`, replacement), value);
  const started = Date.now();
  process.stdout.write(`::group::${entry.name}\n`);
  let outcome: { exitCode: number | null; signal: string | null; timedOut: boolean } = {
    exitCode: 0,
    signal: null,
    timedOut: false,
  };
  for (const args of [...(entry.before ?? []), entry.command]) {
    const command = args.map(fill);
    log.write(`$ bun ${command.join(" ")}\n`);
    outcome = await runCommand(command, environment, log, timeoutMs);
    if (outcome.exitCode !== 0 || outcome.timedOut) break;
  }
  process.stdout.write("::endgroup::\n");
  await new Promise((done) => log.end(done));
  const seconds = Math.round((Date.now() - started) / 1000);
  const passed = outcome.exitCode === 0 && !outcome.timedOut;
  const status: EntryStatus = passed ? "passed" : entry.knownFailure ? "known failure" : "failed";
  const verdict = passed ? "passed" : outcome.timedOut ? "timed out" : `failed (${outcome.exitCode ?? outcome.signal})`;
  const mark = { passed: "ok  ", failed: "FAIL", "known failure": "KNOWN" }[status];
  process.stdout.write(`${mark} ${entry.name}: ${verdict} in ${seconds} s\n`);
  if (status === "failed") process.stdout.write(`::error title=E2E ${entry.name}::${verdict}. Log: ${logPath}\n`);
  if (status === "known failure")
    process.stdout.write(`::warning title=E2E ${entry.name}::${verdict}, a known failure: ${entry.knownFailure}\n`);
  if (passed && entry.knownFailure)
    process.stdout.write(
      `::warning title=E2E ${entry.name}::passed. Remove its knownFailure in scripts/ci-e2e-suites.ts.\n`,
    );
  return { name: entry.name, status, knownFailure: entry.knownFailure ?? null, ...outcome, seconds, log: logPath };
}

async function startStorybook(): Promise<{ url: string; stop: () => void }> {
  const port = 6_006;
  const url = `http://127.0.0.1:${port}`;
  const child = spawn(
    resolve(ROOT, "node_modules/.bin/storybook"),
    ["dev", "--ci", "--no-open", "--host", "127.0.0.1", "--port", String(port), "--exact-port"],
    { cwd: ROOT, stdio: ["ignore", "inherit", "inherit"], detached: true },
  );
  let exited = false;
  child.on("exit", () => {
    exited = true;
  });
  const stop = () => {
    stopGroup(child.pid, "SIGTERM");
    setTimeout(() => stopGroup(child.pid, "SIGKILL"), STOP_GRACE_MS).unref();
  };
  const deadline = Date.now() + STORYBOOK_START_MS;
  while (!(await answers(`${url}/index.json`))) {
    if (exited) throw new Error("Storybook stopped before it answered.");
    if (Date.now() > deadline) {
      stop();
      throw new Error("Storybook did not answer in time.");
    }
    await new Promise((done) => setTimeout(done, 2_000));
  }
  await warmStorybook(url);
  return { url, stop };
}

async function warmStorybook(url: string): Promise<void> {
  const { chromium } = await import("playwright-core");
  const browser = await chromium.launch();
  try {
    const page = await browser.newPage();
    for (let visit = 0; visit < 2; visit += 1) {
      await page.goto(`${url}/iframe.html?id=${WARM_UP_STORY}&viewMode=story`, {
        waitUntil: "networkidle",
        timeout: STORYBOOK_START_MS,
      });
    }
  } finally {
    await browser.close();
  }
}

async function answers(url: string): Promise<boolean> {
  try {
    return (await fetch(url)).ok;
  } catch {
    return false;
  }
}

function count(results: EntryResult[], status: EntryStatus): number {
  return results.filter((result) => result.status === status).length;
}

function writeSummary(group: CiE2eGroup, shard: number, results: EntryResult[]): string {
  const folder = join(OUT, `${group.name}-${shard}`);
  mkdirSync(folder, { recursive: true });
  const failed = results.filter((result) => result.status === "failed");
  const summary = { group: group.name, shard, shards: group.shards, passed: failed.length === 0, results };
  writeFileSync(join(folder, "summary.json"), `${JSON.stringify(summary, null, 2)}\n`);
  const stepSummary = process.env.GITHUB_STEP_SUMMARY;
  if (stepSummary) {
    const rows = results.map(
      (result) =>
        `| ${result.status} | ${result.name} | ${result.seconds} s | ${result.timedOut ? "timed out" : (result.exitCode ?? result.signal)} | ${result.knownFailure ?? ""} |`,
    );
    appendFileSync(
      stepSummary,
      [
        `### ${group.name} ${shard}/${group.shards}: ${count(results, "passed")} passed, ${failed.length} failed, ${count(results, "known failure")} known failures`,
        "",
        "| Result | Script | Time | Exit | Known failure |",
        "| --- | --- | --- | --- | --- |",
        ...rows,
        "",
      ].join("\n"),
    );
  }
  return join(folder, "summary.json");
}

const selected = selectedNames(parsed.values.only);
if (parsed.values.list) {
  for (const group of CI_E2E_GROUPS) {
    process.stdout.write(`${group.name} (${group.runner}, ${group.shards} shards)\n`);
    for (const entry of group.entries) process.stdout.write(`  ${entry.name}\n`);
  }
  process.exit(0);
}
if (parsed.values.matrix) {
  process.stdout.write(`${JSON.stringify(matrix(selected))}\n`);
  process.exit(0);
}
const group = CI_E2E_GROUPS.find((candidate) => candidate.name === parsed.values.group);
if (!group) throw new Error(`Name a group with --group: ${CI_E2E_GROUPS.map((entry) => entry.name).join(", ")}.`);
const shard = parseShard(parsed.values.shard, group);
const entries = shardEntries(group, shard, selected);
const logs = join(OUT, "logs");
mkdirSync(logs, { recursive: true });
const storybook = group.setup === "storybook" && entries.length > 0 ? await startStorybook() : null;
const results: EntryResult[] = [];
try {
  for (const entry of entries) results.push(await runEntry(entry, { storybook: storybook?.url ?? "" }, logs));
} finally {
  storybook?.stop();
}
const summaryPath = writeSummary(group, shard, results);
const failed = results.filter((result) => result.status === "failed");
process.stdout.write(
  `${count(results, "passed")} passed, ${failed.length} failed, ${count(results, "known failure")} known failures of ${results.length} E2E scripts. Summary: ${summaryPath}\n${failed.map((result) => `  failed: ${result.name}`).join("\n")}\n`,
);
process.exit(failed.length > 0 ? 1 : 0);
