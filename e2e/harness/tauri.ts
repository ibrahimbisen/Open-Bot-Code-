import { existsSync, readFileSync } from "node:fs";
import { join } from "node:path";
import type { Outcome, ScenarioResult } from "./scenario";
import type { PageHello } from "./step-server";

export const TAURI_OWNER = "CORE3 (Tauri shell)";
export const TAURI_SCENARIOS = ["explorer"];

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
  egressBlocked: string[];
  error: string | null;
}

export type TauriComparison = "same" | "differs" | "regression" | "both-fail" | "no-baseline" | "skipped";

export interface TauriRow {
  id: string;
  status: ScenarioResult["status"];
  comparison: TauriComparison;
  diff: string[];
  ms: number;
}

export function tauriFolder(runDir: string): string {
  return join(runDir, "tauri");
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
  return `Web data: profile ${data.profile ?? "not logged"}; store seen during the run: ${seen}; removed at the quit: ${data.removed ? "yes" : "no"}; store left afterwards: ${left}${data.problem ? `; ${data.problem}` : ""}.`;
}

function sameValue(left: unknown, right: unknown): boolean {
  return JSON.stringify(left ?? null) === JSON.stringify(right ?? null);
}

function outcomeDiff(baseline: Outcome, current: Outcome): string[] {
  const keys = [...new Set([...Object.keys(baseline), ...Object.keys(current)])].sort();
  return keys
    .filter((key) => !sameValue(baseline[key], current[key]))
    .map(
      (key) =>
        `${key}: Electron=${JSON.stringify(baseline[key] ?? null)} Tauri=${JSON.stringify(current[key] ?? null)}`,
    );
}

export function compareTauri(result: TauriResult, baseline: ScenarioResult[] | null): TauriRow[] {
  return result.scenarios.map((entry) => {
    const base = baseline?.find((row) => row.id === entry.id) ?? null;
    const row: TauriRow = { id: entry.id, status: entry.status, comparison: "no-baseline", diff: [], ms: entry.ms };
    if (entry.status === "skip" || entry.status === "blocked") row.comparison = "skipped";
    else if (!base) row.comparison = "no-baseline";
    else if (entry.status === "fail") row.comparison = base.status === "fail" ? "both-fail" : "regression";
    else {
      row.diff = outcomeDiff(base.outcome, entry.outcome);
      row.comparison = row.diff.length === 0 ? "same" : "differs";
    }
    return row;
  });
}

export function tauriMarkdown(result: TauriResult, baseline: ScenarioResult[] | null): string[] {
  const rows = compareTauri(result, baseline);
  const lines = [
    "",
    "## Scenarios on the Tauri shell",
    "",
    `Status: **${result.status}** (owner ${result.owner}); shell built ${result.binaryBuiltAt ?? "?"} (page bundle ${result.pageBuiltAt ?? "?"}); page mode \`${result.mode}\`${result.render ? ", render test mode" : ""}; ${Math.round(result.ms / 1000)} s.` +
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
    ...(result.ipc ? ipcMarkdown(result.ipc) : []),
    "",
    "| scenario | Tauri | vs Electron flags off | ms |",
    "|---|---|---|---|",
  ];
  for (const row of rows) {
    const detail = row.diff.length > 0 ? ` (${row.diff.slice(0, 4).join("; ")})` : "";
    lines.push(`| ${row.id} | ${row.status} | ${row.comparison}${detail} | ${row.ms} |`);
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
