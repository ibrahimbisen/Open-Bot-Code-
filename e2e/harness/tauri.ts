import { existsSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { notReadyChannel, PORT_FLAGGED_STEPS, PORT_SCENARIO_IDS } from "../scenarios/ports";
import { valueDiff } from "./diff";
import type { Outcome, ScenarioResult } from "./scenario";
import type { PageHello } from "./step-server";

export const TAURI_OWNER = "CORE3 (Tauri shell)";
export const TAURI_SCENARIOS = ["explorer", "browser", ...PORT_SCENARIO_IDS];

export interface TauriIpcChannel {
  channel: string;
  calls: number;
  answered: number;
  notImplemented: number;
  failed: number;
  message: string | null;
}

export interface TauriWebData {
  profile: string | null;
  storeSeen: boolean | null;
  removed: boolean;
  problem: string | null;
  storeLeft: boolean | null;
  cleaned?: boolean;
}

export interface TauriQuit {
  exitedOnTerm: boolean;
  ms: number | null;
  exit: string | null;
  leftovers: string[];
}

export interface TauriResult {
  status: "pass" | "fail" | "blocked" | "missing";
  owner: string;
  mode: string;
  render: boolean;
  binary?: string;
  binaryBuiltAt: string | null;
  pageBuiltAt: string | null;
  startedAt: string;
  ms: number;
  hello: PageHello | null;
  page: {
    title: string;
    rootChildren: number;
    text: string;
    groups: number;
    probe: string;
  } | null;
  scenarios: ScenarioResult[];
  pageErrors: string[];
  windows: { seen: number; visible: number; frontChanged: boolean; shellWasFront: number };
  quit: TauriQuit | null;
  ipc: TauriIpcChannel[] | null;
  webData: TauriWebData | null;
  effects?: Record<string, number> | null;
  egressBlocked: string[];
  error: string | null;
}

export type TauriComparison = "same" | "differs" | "not-ready" | "regression" | "both-fail" | "no-baseline" | "skipped";

export interface TauriRow {
  id: string;
  status: ScenarioResult["status"];
  comparison: TauriComparison;
  diff: string[];
  unflagged: string[];
  notReady: string[];
  ready: string;
  ms: number;
}

export interface TauriBaseline {
  name: string;
  flags: Record<string, string>;
  startedAt: string | null;
  scenarios: ScenarioResult[];
}

export function tauriFolder(runDir: string): string {
  return join(runDir, "tauri");
}

export function tauriBaselineFolder(runDir: string): string {
  return join(tauriFolder(runDir), "electron-base");
}

export function readTauriBaseline(runDir: string): TauriBaseline | null {
  const path = join(tauriBaselineFolder(runDir), "result.json");
  if (!existsSync(path)) return null;
  const parsed: {
    profile?: { name?: string; flags?: Record<string, string> };
    startedAt?: string;
    scenarios?: ScenarioResult[];
  } = JSON.parse(readFileSync(path, "utf8"));
  return {
    name: parsed.profile?.name ?? "?",
    flags: parsed.profile?.flags ?? {},
    startedAt: parsed.startedAt ?? null,
    scenarios: parsed.scenarios ?? [],
  };
}

export function readTauriResult(runDir: string): TauriResult | null {
  const path = join(tauriFolder(runDir), "result.json");
  if (!existsSync(path)) return null;
  const parsed: TauriResult = JSON.parse(readFileSync(path, "utf8"));
  return parsed;
}

const IPC_MARK = "[ipc-result] ";

interface IpcLogLine {
  channel?: string;
  outcome?: string;
  message?: string;
}

export function ipcFromLog(text: string): TauriIpcChannel[] {
  const channels = new Map<string, TauriIpcChannel>();
  for (const line of text.split("\n")) {
    const at = line.indexOf(IPC_MARK);
    if (at < 0) continue;
    let entry: IpcLogLine;
    try {
      entry = JSON.parse(line.slice(at + IPC_MARK.length));
    } catch {
      continue;
    }
    const channel = entry.channel ?? "?";
    const row = channels.get(channel) ?? {
      channel,
      calls: 0,
      answered: 0,
      notImplemented: 0,
      failed: 0,
      message: null,
    };
    row.calls += 1;
    if (entry.outcome === "answered") row.answered += 1;
    else if (entry.outcome === "not_implemented") row.notImplemented += 1;
    else {
      row.failed += 1;
      row.message ??= (entry.message ?? entry.outcome ?? "no outcome").slice(0, 300);
    }
    channels.set(channel, row);
  }
  return [...channels.values()].sort((left, right) => left.channel.localeCompare(right.channel));
}

const EFFECT_MARK = "[shell-effect] ";

export function effectsFromLog(text: string): Record<string, number> {
  const counts: Record<string, number> = {};
  for (const line of text.split("\n")) {
    const at = line.indexOf(EFFECT_MARK);
    if (at < 0) continue;
    let entry: { effect?: string };
    try {
      entry = JSON.parse(line.slice(at + EFFECT_MARK.length));
    } catch {
      continue;
    }
    const name = entry.effect ?? "?";
    counts[name] = (counts[name] ?? 0) + 1;
  }
  return counts;
}

function effectsMarkdown(effects: Record<string, number>): string {
  const listed = Object.entries(effects)
    .sort(([left], [right]) => left.localeCompare(right))
    .map(([name, count]) => `${name} ${count}`);
  return `Shell effects (\`[shell-effect]\` lines; in test mode nothing opens and the clipboard stays in the app): ${listed.length > 0 ? listed.join(", ") : "none"}.`;
}

export function webDataFromLog(text: string): TauriWebData {
  const profile = /web data profile of the data folder.*?\bprofile=([0-9a-fA-F-]{36})/u.exec(text)?.[1] ?? null;
  const problem = /test mode: the web data was not removed.*$/mu.exec(text)?.[0] ?? null;
  return {
    profile,
    storeSeen: null,
    removed: text.includes("test mode: the web data was removed"),
    problem: problem ? problem.slice(0, 300) : null,
    storeLeft: null,
  };
}

function ipcMarkdown(channels: TauriIpcChannel[]): string[] {
  const calls = channels.reduce((sum, row) => sum + row.calls, 0);
  const answered = channels.filter((row) => row.answered > 0);
  const refused = channels.filter((row) => row.notImplemented > 0);
  const failed = channels.filter((row) => row.failed > 0);
  return [
    "",
    `IPC (the shell's \`[ipc-result]\` lines, the harness's own calls included): ${calls} calls on ${channels.length} channels; ${answered.length} channels answered.`,
    `Not implemented (${refused.length}): ${refused.map((row) => `\`${row.channel}\``).join(", ") || "none"}.`,
    `Failed (${failed.length}): ${failed.map((row) => `\`${row.channel}\` (${(row.message ?? "").slice(0, 160)})`).join(", ") || "none"}.`,
  ];
}

function webDataMarkdown(data: TauriWebData): string {
  const left = data.storeLeft === null ? "not checked" : data.storeLeft ? "**yes**" : "no";
  const seen = data.storeSeen === null ? "not checked" : data.storeSeen ? "yes" : "no";
  const cleaned =
    data.cleaned === undefined ? "" : data.cleaned ? "; the harness removed it" : "; the harness could not remove it";
  return `Web data: profile ${data.profile ?? "not logged"}; store seen during the run: ${seen}; removed at the quit: ${data.removed ? "yes" : "no"}; store left afterwards: ${left}${cleaned}${data.problem ? `; ${data.problem}` : ""}.`;
}

function notReadyOf(entry: ScenarioResult): string[] {
  const fromOutcome = Object.values(entry.outcome)
    .map(notReadyChannel)
    .filter((channel): channel is string => channel !== null);
  const listed = entry.evidence?.notReady;
  const fromEvidence = Array.isArray(listed)
    ? listed.filter((channel): channel is string => typeof channel === "string")
    : [];
  return [...new Set([...fromOutcome, ...fromEvidence])].sort();
}

function outcomeDiff(baseline: Outcome, current: Outcome, skipped: Set<string>): string[] {
  const keys = [...new Set([...Object.keys(baseline), ...Object.keys(current)])].sort();
  return keys
    .filter((key) => notReadyChannel(current[key]) === null && !skipped.has(key))
    .flatMap((key) => valueDiff(key, baseline[key], current[key], ["Electron", "Tauri"]));
}

function unflaggedKeys(entry: ScenarioResult, baseline: TauriBaseline | null): Map<string, string> {
  const out = new Map<string, string>();
  for (const [key, flag] of Object.entries(PORT_FLAGGED_STEPS[entry.id] ?? {})) {
    if (baseline && !baseline.flags[flag] && key in entry.outcome && notReadyChannel(entry.outcome[key]) === null)
      out.set(key, flag);
  }
  return out;
}

export function compareTauri(result: TauriResult, baseline: TauriBaseline | null): TauriRow[] {
  return result.scenarios.map((entry) => {
    const base = baseline?.scenarios.find((row) => row.id === entry.id) ?? null;
    const notReady = notReadyOf(entry);
    const unflagged = unflaggedKeys(entry, baseline);
    const keys = Object.keys(entry.outcome);
    const ready = keys.filter((key) => notReadyChannel(entry.outcome[key]) === null).length;
    const row: TauriRow = {
      id: entry.id,
      status: entry.status,
      comparison: "no-baseline",
      diff: [],
      unflagged: [...unflagged].map(([key, flag]) => `${key} (${flag})`),
      notReady,
      ready: keys.length > 0 ? `${ready}/${keys.length}` : "",
      ms: entry.ms,
    };
    if (entry.status === "skip") row.comparison = "skipped";
    else if (entry.status === "blocked") row.comparison = notReady.length > 0 ? "not-ready" : "skipped";
    else if (!base) row.comparison = "no-baseline";
    else if (entry.status === "fail") row.comparison = base.status === "fail" ? "both-fail" : "regression";
    else if (base.status !== "pass") row.comparison = "no-baseline";
    else {
      row.diff = outcomeDiff(base.outcome, entry.outcome, new Set(unflagged.keys()));
      row.comparison = row.diff.length > 0 ? "differs" : notReady.length > 0 ? "not-ready" : "same";
    }
    return row;
  });
}

export function tauriMarkdown(result: TauriResult, baseline: TauriBaseline | null): string[] {
  const rows = compareTauri(result, baseline);
  const lines = [
    "",
    "## Scenarios on the Tauri shell",
    "",
    `Status: **${result.status}** (owner ${result.owner}); shell (${result.binary ?? "built"}) built ${result.binaryBuiltAt ?? "?"} (page bundle ${result.pageBuiltAt ?? "?"}); page mode \`${result.mode}\`${result.render ? ", render test mode" : ""}; ${Math.round(result.ms / 1000)} s.` +
      (result.error ? ` ${result.error}` : ""),
    `Page: ${result.hello ? `ready ${result.hello.href}, visibility ${result.hello.visibility}, focus ${result.hello.focus}` : "no report"}.` +
      ` Windows: ${result.windows.seen} seen, ${result.windows.visible} could be seen; front app changed: ${result.windows.frontChanged}.`,
    result.page
      ? `Page state: title "${result.page.title}", #root children ${result.page.rootChildren}, window.codebot groups ${result.page.groups}; \`getAppInfo\`: ${result.page.probe}; text: "${result.page.text.slice(0, 200)}".`
      : "Page state: not read.",
    result.quit
      ? `Quit: ${result.quit.exitedOnTerm ? `SIGTERM ended it in ${result.quit.ms} ms` : `did not end on SIGTERM (${result.quit.exit ?? "?"})`}; leftovers ${result.quit.leftovers.length}.`
      : "Quit: not reached.",
    ...(result.webData ? [webDataMarkdown(result.webData)] : []),
    ...(result.effects ? [effectsMarkdown(result.effects)] : []),
    ...(result.ipc ? ipcMarkdown(result.ipc) : []),
    "",
    baseline
      ? `Baseline: the same scenarios in the Electron app, flag set \`${baseline.name}\`${baseline.startedAt ? ` (started ${baseline.startedAt})` : ""}.`
      : "Baseline: none.",
    "",
    "| scenario | Tauri | vs Electron | steps answered | not ready | ms |",
    "|---|---|---|---|---|---|",
  ];
  for (const row of rows) {
    const missing = row.notReady.length > 0 ? row.notReady.map((channel) => `\`${channel}\``).join(", ") : "";
    const count = row.diff.length > 0 ? ` (${row.diff.length})` : "";
    lines.push(`| ${row.id} | ${row.status} | ${row.comparison}${count} | ${row.ready} | ${missing} | ${row.ms} |`);
  }
  const differing = rows.filter((row) => row.diff.length > 0);
  if (differing.length > 0) {
    lines.push("", "Differences (Electron, then Tauri; paths in the normalized outcome):");
    for (const row of differing) {
      for (const line of row.diff.slice(0, 12)) lines.push(`- ${row.id}: ${line}`);
      if (row.diff.length > 12) lines.push(`- ${row.id}: ${row.diff.length - 12} more`);
    }
  }
  const unflagged = rows.filter((row) => row.unflagged.length > 0);
  if (unflagged.length > 0) {
    lines.push("", "Not compared (the answer depends on a switch the Electron baseline runs without):");
    for (const row of unflagged) lines.push(`- ${row.id}: ${row.unflagged.join(", ")}`);
  }
  const failed = result.scenarios.filter((entry) => entry.detail);
  if (failed.length > 0) {
    lines.push("");
    for (const entry of failed) lines.push(`- ${entry.id}: ${entry.detail?.slice(0, 400)}`);
  }
  if (result.pageErrors.length > 0) {
    lines.push(
      "",
      `Page errors (${result.pageErrors.length}): ${result.pageErrors.slice(0, 3).join(" | ").slice(0, 600)}`,
    );
  }
  return lines;
}
