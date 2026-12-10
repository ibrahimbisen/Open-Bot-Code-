import { execFileSync } from "node:child_process";
import { basename } from "node:path";

export interface ProcessInfo {
  pid: number;
  ppid: number;
  pgid: number;
  command: string;
}

export function processTable(): ProcessInfo[] {
  if (process.platform === "win32") return [];
  const text = execFileSync("ps", ["-A", "-o", "pid=,ppid=,pgid=,command="], { encoding: "utf8", maxBuffer: 32 << 20 });
  const rows: ProcessInfo[] = [];
  for (const line of text.split("\n")) {
    const match = /^\s*(\d+)\s+(\d+)\s+(\d+)\s+(.*)$/u.exec(line);
    if (!match?.[1] || !match[2] || !match[3] || match[4] === undefined) continue;
    rows.push({ pid: Number(match[1]), ppid: Number(match[2]), pgid: Number(match[3]), command: match[4] });
  }
  return rows;
}

export function descendants(rootPid: number, table: ProcessInfo[] = processTable()): ProcessInfo[] {
  const children = new Map<number, ProcessInfo[]>();
  for (const row of table) {
    const list = children.get(row.ppid) ?? [];
    list.push(row);
    children.set(row.ppid, list);
  }
  const found: ProcessInfo[] = [];
  const queue = [rootPid];
  while (queue.length > 0) {
    const pid = queue.shift();
    if (pid === undefined) break;
    for (const child of children.get(pid) ?? []) {
      found.push(child);
      queue.push(child.pid);
    }
  }
  return found;
}

export function executableName(command: string): string {
  const first = command.split(/\s+/u)[0] ?? command;
  return basename(first);
}

export const RUST_BINARIES = [
  "codebot-core",
  "codebot-db-host",
  "codebot-main-db",
  "claude-host",
  "provider-host",
  "codebot-browser-host",
  "codebot-os-host",
  "codebot-remote-host",
  "workflows-probe",
  "services-probe",
  "team-probe",
  "catalog-probe",
] as const;

const RUST_NAMES: ReadonlySet<string> = new Set(RUST_BINARIES);

export function rustSidecars(rows: ProcessInfo[]): string[] {
  const names = new Set<string>();
  for (const row of rows) {
    const name = executableName(row.command);
    if (RUST_NAMES.has(name)) names.add(name);
  }
  return [...names].sort();
}

export function browserExecutables(rows: ProcessInfo[]): string[] {
  const paths = new Set<string>();
  for (const row of rows) {
    if (!row.command.includes("--headless") || row.command.includes("--type=")) continue;
    paths.add(row.command.split(" --")[0] ?? row.command);
  }
  return [...paths].sort();
}

export function stillRunning(rows: ProcessInfo[]): ProcessInfo[] {
  const live = new Map(processTable().map((row) => [row.pid, row]));
  return rows.filter((row) => live.get(row.pid)?.command === row.command);
}

export function isAlive(pid: number): boolean {
  try {
    process.kill(pid, 0);
    return true;
  } catch {
    return false;
  }
}

export function killTree(rows: ProcessInfo[], signal: NodeJS.Signals = "SIGKILL"): void {
  for (const row of stillRunning(rows)) {
    try {
      process.kill(row.pid, signal);
    } catch {}
  }
}
