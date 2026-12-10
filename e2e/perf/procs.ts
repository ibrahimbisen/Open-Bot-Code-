import { execFile } from "node:child_process";
import { mkdtemp, readFile, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { basename, join } from "node:path";
import { promisify } from "node:util";
import { descendants, type ProcessInfo, processTable } from "../harness/processes";

const run = promisify(execFile);

export interface ProcSample {
  pid: number;
  kind: string;
  rssBytes: number;
  footprintBytes: number | null;
  command: string;
}

export interface Sample {
  at: string;
  sinceLaunchMs: number;
  processes: ProcSample[];
  totals: { footprintBytes: number; rssBytes: number; count: number };
  /** footprint's own "total footprint" for the same set (one call over all pids). */
  footprintTool: number | null;
  /** Dirty bytes per footprint category, summed over the set (top entries). */
  categories: Record<string, number>;
  excluded: ProcSample[];
}

const WEBKIT = /com\.apple\.WebKit\.(WebContent|GPU|Networking)/u;

export function webkitProcesses(table: ProcessInfo[] = processTable()): ProcessInfo[] {
  return table.filter((row) => WEBKIT.test(row.command));
}

/** A short name for a process of the measured app. */
export function classify(command: string): string {
  const exe = basename(command.split(/\s+--?/u)[0]?.trim() ?? command);
  const type = /--type=([a-z-]+)/u.exec(command)?.[1];
  const utility = /--utility-sub-type=([A-Za-z.]+)/u.exec(command)?.[1];
  const webkit = WEBKIT.exec(command)?.[1];
  if (webkit) return `webkit-${webkit.toLowerCase()}`;
  if (/chrome_crashpad_handler/u.test(command)) return "crashpad";
  if (/Google Chrome for Testing|chrome-for-testing|Chromium|Brave Browser|Google Chrome/u.test(command)) {
    return type ? `cft-${type}${utility ? `:${utility.split(".").at(-1)}` : ""}` : "cft-browser";
  }
  if (/Electron Helper|Electron\.app|\/Electron( |$)/u.test(command)) {
    if (!type) return "electron-main";
    if (type === "utility") return `electron-utility:${utility?.split(".").at(-1) ?? "?"}`;
    return `electron-${type}`;
  }
  if (/codebot-tauri-shell/u.test(exe)) return "tauri-shell";
  if (/^velmd\b/u.test(exe)) return "velmd";
  if (/^(codebot-|provider-host|claude-host|.*-probe$)/u.test(exe)) return `rust:${exe}`;
  if (exe === "sh" || exe === "bash") return "shell";
  if (exe === "node") return "node";
  return exe;
}

/** RSS (bytes) of each pid from one ps call. */
async function rssOf(pids: number[]): Promise<Map<number, { rss: number; command: string }>> {
  const result = new Map<number, { rss: number; command: string }>();
  if (pids.length === 0) return result;
  const { stdout } = await run("ps", ["-o", "pid=,rss=,command=", "-p", pids.join(",")], {
    maxBuffer: 16 << 20,
  }).catch((error: { stdout?: string }) => ({ stdout: error.stdout ?? "" }));
  for (const line of stdout.split("\n")) {
    const match = /^\s*(\d+)\s+(\d+)\s+(.*)$/u.exec(line);
    if (!match?.[1] || !match[2]) continue;
    result.set(Number(match[1]), { rss: Number(match[2]) * 1024, command: match[3] ?? "" });
  }
  return result;
}

interface FootprintJson {
  processes?: Array<{ pid: number; footprint: number; categories?: Record<string, { dirty?: number }> }>;
  "total footprint"?: number;
  summary?: Record<string, { dirty?: number }>;
}

/** phys_footprint per pid (footprint tool, one call), its own total, and the dirty bytes per category. */
async function footprintOf(
  pids: number[],
  withCategories: boolean,
): Promise<{ perPid: Map<number, number>; total: number | null; categories: Record<string, number> }> {
  const perPid = new Map<number, number>();
  const categories: Record<string, number> = {};
  if (pids.length === 0) return { perPid, total: null, categories };
  const dir = await mkdtemp(join(tmpdir(), "perf-fp-"));
  const file = join(dir, "fp.json");
  const args = ["-f", "bytes", "-j", file, ...(withCategories ? [] : ["--noCategories"])];
  for (const pid of pids) args.push("-p", String(pid));
  try {
    await run("footprint", args, { maxBuffer: 64 << 20, timeout: 60_000 }).catch(() => undefined);
    const parsed: FootprintJson = JSON.parse(await readFile(file, "utf8"));
    for (const entry of parsed.processes ?? []) perPid.set(entry.pid, entry.footprint);
    for (const [name, value] of Object.entries(parsed.summary ?? {})) {
      if (name === "total") continue;
      if (typeof value?.dirty === "number") categories[name] = value.dirty;
    }
    return { perPid, total: parsed["total footprint"] ?? null, categories };
  } catch {
    return { perPid, total: null, categories };
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
}

export interface ProcessSet {
  /** The pids that belong to the app now (refreshed at each sample). */
  pids(): number[];
  /** Pids that belong to the app but are left out of the totals (the fake provider). */
  excluded(): number[];
}

/** The Electron app: the main process, every descendant, and processes that name the session folder (crashpad). */
export function electronSet(mainPid: number, sessionRoot: string): ProcessSet {
  const scan = () => {
    const table = processTable();
    const tree = [mainPid, ...descendants(mainPid, table).map((row) => row.pid)];
    const extra = table.filter((row) => row.command.includes(sessionRoot) && !tree.includes(row.pid));
    const all = [...tree, ...extra.map((row) => row.pid)];
    const commands = new Map(table.map((row) => [row.pid, row.command]));
    const fake = all.filter((pid) => /fake-codex\.cjs|codex app-server/u.test(commands.get(pid) ?? ""));
    const fakeTree = new Set(fake.flatMap((pid) => [pid, ...descendants(pid, table).map((row) => row.pid)]));
    return { all: all.filter((pid) => !fakeTree.has(pid)), fake: [...fakeTree] };
  };
  return { pids: () => scan().all, excluded: () => scan().fake };
}

/** The Tauri shell: its process tree plus the WebKit XPC services (parent launchd) it owns. */
export function tauriSet(shellPid: number, ownedWebkit: () => number[]): ProcessSet {
  return {
    pids: () => {
      const table = processTable();
      const live = new Set(table.map((row) => row.pid));
      return [shellPid, ...descendants(shellPid, table).map((row) => row.pid), ...ownedWebkit()].filter((pid) =>
        live.has(pid),
      );
    },
    excluded: () => [],
  };
}

export async function sampleOnce(set: ProcessSet, launchedAt: number, withCategories: boolean): Promise<Sample> {
  const pids = [...new Set(set.pids())];
  const excludedPids = [...new Set(set.excluded())];
  const [rss, fp, rssExcluded] = await Promise.all([
    rssOf(pids),
    footprintOf(pids, withCategories),
    rssOf(excludedPids),
  ]);
  const processes: ProcSample[] = pids
    .filter((pid) => rss.has(pid))
    .map((pid) => {
      const row = rss.get(pid);
      return {
        pid,
        kind: classify(row?.command ?? ""),
        rssBytes: row?.rss ?? 0,
        footprintBytes: fp.perPid.get(pid) ?? null,
        command: (row?.command ?? "").slice(0, 300),
      };
    });
  const excluded: ProcSample[] = excludedPids
    .filter((pid) => rssExcluded.has(pid))
    .map((pid) => ({
      pid,
      kind: classify(rssExcluded.get(pid)?.command ?? ""),
      rssBytes: rssExcluded.get(pid)?.rss ?? 0,
      footprintBytes: null,
      command: (rssExcluded.get(pid)?.command ?? "").slice(0, 300),
    }));
  const topCategories = Object.fromEntries(
    Object.entries(fp.categories)
      .sort((a, b) => b[1] - a[1])
      .slice(0, 25),
  );
  return {
    at: new Date().toISOString(),
    sinceLaunchMs: Date.now() - launchedAt,
    processes,
    totals: {
      footprintBytes: processes.reduce((sum, row) => sum + (row.footprintBytes ?? 0), 0),
      rssBytes: processes.reduce((sum, row) => sum + row.rssBytes, 0),
      count: processes.length,
    },
    footprintTool: fp.total,
    categories: topCategories,
    excluded,
  };
}

/** Three readings, 2 s apart; the one with the median footprint total is kept (all three are stored). */
export async function samplePoint(
  set: ProcessSet,
  launchedAt: number,
): Promise<{ median: Sample; readings: Array<{ footprintBytes: number; rssBytes: number; count: number }> }> {
  const readings: Sample[] = [];
  for (let index = 0; index < 3; index += 1) {
    readings.push(await sampleOnce(set, launchedAt, index === 1));
    if (index < 2) await new Promise((done) => setTimeout(done, 2_000));
  }
  const sorted = [...readings].sort((a, b) => a.totals.footprintBytes - b.totals.footprintBytes);
  const median = sorted[1] ?? readings[0];
  if (!median) throw new Error("No sample.");
  // Keep the category breakdown of the middle reading (the only one taken with categories).
  const withCategories = readings[1];
  return {
    median: { ...median, categories: withCategories?.categories ?? median.categories },
    readings: readings.map((reading) => reading.totals),
  };
}
