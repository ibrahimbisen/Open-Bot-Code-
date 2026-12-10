import { existsSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { valueDiff } from "./diff";
import { folderName, PROFILES, profileByName } from "./flags";
import type { Outcome, ScenarioResult, ScenarioStatus } from "./scenario";
import type { SessionResult } from "./session";
import { readShellResult, type ShellResult, shellMarkdown } from "./shell";
import {
  compareTauri,
  readTauriBaseline,
  readTauriResult,
  type TauriBaseline,
  type TauriResult,
  tauriMarkdown,
} from "./tauri";
import { writeTauriCoverage } from "./tauri-coverage";

export type Comparison = "baseline" | "same" | "differs" | "regression" | "both-fail" | "blocked" | "skipped" | "fixed";

export interface Cell {
  status: ScenarioStatus | "missing";
  comparison: Comparison;
  diff?: string[];
  detail?: string;
}

export interface ProfileSummary {
  name: string;
  owner: string;
  flags: Record<string, string>;
  verdict: "baseline" | "safe" | "partial" | "unproven" | "fails";
  cells: Record<string, Cell>;
  failures: Array<{ scenario: string; comparison: Comparison; detail: string }>;
  sidecarsSeen: string[];
  minutes: number;
}

export interface RunSummary {
  scenarios: string[];
  profiles: ProfileSummary[];
  shell?: ShellResult | null;
  tauri?: TauriResult | null;
  tauriBaseline?: TauriBaseline | null;
}

const ORDER = [
  "boot",
  "startup",
  "agent",
  "explorer",
  "skills",
  "turn",
  "tools",
  "routines",
  "workflows",
  "browser",
  "messaging",
  "team",
  "claude",
  "acp",
  "kimi",
  "shutdown",
  "restart",
  "providers-restart",
  "crash-orphans",
  "crash",
  "shutdown-after-crash",
  "turn-ends",
  "rust-live",
  "relaunch",
  "session",
];

const PROFILE_SPECIFIC = new Set(["rust-live", "crash-orphans"]);

function sameValue(left: unknown, right: unknown): boolean {
  return JSON.stringify(left) === JSON.stringify(right);
}

function outcomeDiff(baseline: Outcome, current: Outcome): string[] {
  const keys = new Set([...Object.keys(baseline), ...Object.keys(current)]);
  const diff: string[] = [];
  for (const key of keys) {
    if (!sameValue(baseline[key], current[key]))
      diff.push(...valueDiff(key, baseline[key], current[key], ["off", "here"]));
  }
  return diff;
}

function compareCell(
  current: ScenarioResult | undefined,
  baseline: ScenarioResult | undefined,
  isBaseline: boolean,
): Cell {
  if (!current) return { status: "missing", comparison: "skipped" };
  const detail = current.detail?.slice(0, 600);
  const base: Cell = { status: current.status, comparison: "same", ...(detail ? { detail } : {}) };
  if (isBaseline) return { ...base, comparison: "baseline" };
  if (current.status === "skip") return { ...base, comparison: "skipped" };
  if (current.status === "blocked") return { ...base, comparison: "blocked" };
  if (PROFILE_SPECIFIC.has(current.id))
    return { ...base, comparison: current.status === "pass" ? "same" : "regression" };
  const baselinePassed = baseline?.status === "pass";
  if (current.status === "fail") return { ...base, comparison: baselinePassed ? "regression" : "both-fail" };
  if (!baselinePassed) return { ...base, comparison: "fixed" };
  const diff = outcomeDiff(baseline?.outcome ?? {}, current.outcome);
  return diff.length === 0 ? base : { ...base, comparison: "differs", diff };
}

const STARTUP_LIMIT_MS = 30_000;

function startupScenario(result: SessionResult): ScenarioResult {
  const slow = result.launches.filter((launch) => launch.ok && launch.ms > STARTUP_LIMIT_MS);
  return {
    id: "startup",
    phase: "first",
    status: slow.length === 0 ? "pass" : "fail",
    ms: Math.max(0, ...result.launches.map((launch) => launch.ms)),
    outcome: { slowLaunches: slow.length },
    evidence: { launches: result.launches.map((launch) => ({ label: launch.label, ms: launch.ms, ok: launch.ok })) },
    ...(slow.length > 0
      ? {
          detail: `Slow start: ${slow.map((launch) => `launch ${launch.label} took ${Math.round(launch.ms / 1000)} s`).join(", ")} (limit ${STARTUP_LIMIT_MS / 1000} s; flags off starts in about 2 s).`,
        }
      : {}),
  };
}

function withStartup(result: SessionResult): SessionResult {
  if (result.launches.length === 0 || result.scenarios.some((scenario) => scenario.id === "startup")) return result;
  return { ...result, scenarios: [...result.scenarios, startupScenario(result)] };
}

export function compareRun(input: Map<string, SessionResult>): RunSummary {
  const results = new Map([...input].map(([name, result]) => [name, withStartup(result)]));
  const off = results.get("off");
  const seenIds = new Set<string>();
  for (const result of results.values()) for (const scenario of result.scenarios) seenIds.add(scenario.id);
  const scenarios = [...ORDER.filter((id) => seenIds.has(id)), ...[...seenIds].filter((id) => !ORDER.includes(id))];
  const profiles: ProfileSummary[] = [];
  for (const [name, result] of results) {
    const isBaseline = name === "off";
    const cells: Record<string, Cell> = {};
    const failures: ProfileSummary["failures"] = [];
    for (const id of scenarios) {
      const current = result.scenarios.find((scenario) => scenario.id === id);
      const baseline = off?.scenarios.find((scenario) => scenario.id === id);
      const cell = compareCell(current, baseline, isBaseline);
      cells[id] = cell;
      const failing = isBaseline
        ? cell.status === "fail"
        : cell.comparison === "regression" || cell.comparison === "differs";
      if (failing || (!isBaseline && (cell.comparison === "blocked" || cell.comparison === "both-fail")))
        failures.push({
          scenario: id,
          comparison: cell.comparison,
          detail: [cell.detail, ...(cell.diff ?? [])].filter(Boolean).join(" | ").slice(0, 900),
        });
    }
    const failed = failures.some((failure) => failure.comparison === "regression" || failure.comparison === "differs");
    const blocked = failures.some((failure) => failure.comparison === "blocked");
    const unproven = failures.some((failure) => failure.comparison === "both-fail");
    profiles.push({
      name,
      owner: result.profile.owner,
      flags: result.profile.flags,
      verdict: isBaseline ? "baseline" : failed ? "fails" : unproven ? "unproven" : blocked ? "partial" : "safe",
      cells,
      failures,
      sidecarsSeen: result.sidecarsSeen,
      minutes: Math.round((result.ms / 60_000) * 10) / 10,
    });
  }
  return { scenarios, profiles };
}

const SYMBOL: Record<Comparison, string> = {
  baseline: "",
  same: "ok",
  differs: "DIFF",
  regression: "FAIL",
  "both-fail": "fail(off too)",
  blocked: "blocked",
  skipped: "skip",
  fixed: "ok(off fails)",
};

function cellText(cell: Cell | undefined): string {
  if (!cell) return "-";
  if (cell.comparison === "baseline") return cell.status === "pass" ? "ok" : cell.status;
  return SYMBOL[cell.comparison];
}

export function summaryMarkdown(runId: string, builtAt: string | null, summary: RunSummary): string {
  const lines: string[] = [];
  lines.push(`# E2E run ${runId}`, "");
  if (summary.profiles.length === 0) {
    if (summary.shell) lines.push(...shellMarkdown(summary.shell));
    if (summary.tauri) lines.push(...tauriMarkdown(summary.tauri, summary.tauriBaseline ?? null));
    return lines.join("\n");
  }
  lines.push(
    `Electron dev build of this tree (main and preload built at ${builtAt ?? "unknown"}), temp profile per flag set, fake Codex, local mocks, egress contained.`,
    "",
  );
  lines.push(`| flag set | owner | verdict | ${summary.scenarios.join(" | ")} |`);
  lines.push(`|---|---|---|${summary.scenarios.map(() => "---").join("|")}|`);
  for (const profile of summary.profiles) {
    lines.push(
      `| ${profile.name} | ${profile.owner} | ${profile.verdict} | ${summary.scenarios.map((id) => cellText(profile.cells[id])).join(" | ")} |`,
    );
  }
  lines.push(
    "",
    "ok = passes and matches the flags-off outcome; DIFF = passes with a different outcome; FAIL = fails while flags-off passes; blocked = cannot be tested without a product change. Verdict: safe = no FAIL or DIFF; partial = safe where tested, some scenario blocked; unproven = a scenario fails with the flags off too, so it says nothing about the flags; fails = at least one FAIL or DIFF.",
    "",
  );
  lines.push("## Failures and blocks", "");
  for (const profile of summary.profiles) {
    for (const failure of profile.failures) {
      lines.push(
        `- **${profile.name}** (${profile.owner}) / ${failure.scenario}: ${failure.comparison}. ${failure.detail}`,
      );
    }
  }
  lines.push("", "## Rust processes seen per flag set", "");
  for (const profile of summary.profiles) {
    lines.push(`- ${profile.name}: ${profile.sidecarsSeen.join(", ") || "none"} (${profile.minutes} min)`);
  }
  lines.push("");
  if (summary.shell) lines.push(...shellMarkdown(summary.shell));
  if (summary.tauri) lines.push(...tauriMarkdown(summary.tauri, summary.tauriBaseline ?? null));
  return lines.join("\n");
}

export function tauriPassed(summary: RunSummary): boolean {
  if (!summary.tauri) return true;
  if (summary.tauri.status === "fail") return false;
  return compareTauri(summary.tauri, summary.tauriBaseline ?? null).every(
    (row) => row.comparison !== "regression" && row.comparison !== "differs",
  );
}

export function runPassed(summary: RunSummary): boolean {
  return (
    summary.shell?.status !== "fail" &&
    summary.profiles.every((profile) =>
      profile.verdict === "baseline"
        ? profile.failures.length === 0
        : profile.verdict === "safe" || profile.verdict === "partial",
    )
  );
}

export function profileFolder(runDir: string, name: string): string {
  return join(runDir, "profiles", folderName(name));
}

export function profileNamesIn(runDir: string): string[] {
  const root = join(runDir, "profiles");
  if (!existsSync(root)) return [];
  const names: string[] = [];
  for (const folder of readdirSync(root)) {
    const path = join(root, folder, "result.json");
    if (!existsSync(path)) continue;
    const result: SessionResult = JSON.parse(readFileSync(path, "utf8"));
    names.push(result.profile.name);
  }
  const rank = (name: string) => {
    const index = PROFILES.findIndex((profile) => profile.name === name);
    return index === -1 ? PROFILES.length : index;
  };
  return names.sort((a, b) => rank(a) - rank(b) || a.localeCompare(b));
}

function missingResult(name: string): SessionResult {
  const failed: ScenarioResult = {
    id: "session",
    phase: "first",
    status: "fail",
    ms: 0,
    outcome: {},
    detail: "The session wrote no result.",
  };
  return {
    profile: profileByName(name),
    startedAt: new Date().toISOString(),
    ms: 0,
    scenarios: [failed],
    launches: [],
    sidecarsSeen: [],
    sidecarsMissing: [],
    crashOrphans: [],
    egressBlocked: [],
    codexEvents: {},
    error: failed.detail ?? null,
  };
}

export function writeSummary(runDir: string, runId: string, names: string[], builtAt: string | null): RunSummary {
  const results = new Map<string, SessionResult>();
  for (const name of names) {
    const path = join(profileFolder(runDir, name), "result.json");
    results.set(name, existsSync(path) ? JSON.parse(readFileSync(path, "utf8")) : missingResult(name));
  }
  const summary = compareRun(results);
  summary.shell = readShellResult(runDir);
  summary.tauri = readTauriResult(runDir);
  const off = results.get("off");
  summary.tauriBaseline =
    readTauriBaseline(runDir) ??
    (off ? { name: "off", flags: off.profile.flags, startedAt: off.startedAt, scenarios: off.scenarios } : null);
  writeTauriCoverage(runDir);
  writeFileSync(join(runDir, "summary.json"), `${JSON.stringify(summary, null, 2)}\n`);
  const markdown = summaryMarkdown(runId, builtAt, summary);
  writeFileSync(join(runDir, "summary.md"), markdown);
  process.stdout.write(`\n${markdown}\n`);
  return summary;
}
