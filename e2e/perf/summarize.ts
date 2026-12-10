// Medians and process breakdown of a measure.ts run: node node_modules/tsx/dist/cli.mjs e2e/perf/summarize.ts <run dir>
import { readdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";

interface ProcSample {
  pid: number;
  kind: string;
  rssBytes: number;
  footprintBytes: number | null;
}
interface PointResult {
  point: string;
  status: string;
  note: string | null;
  sample: {
    processes: ProcSample[];
    totals: { footprintBytes: number; rssBytes: number; count: number };
    footprintTool: number | null;
    categories: Record<string, number>;
  } | null;
  dom: number | null;
  detail: unknown;
}
interface SessionRecord {
  variant: string;
  rep: number;
  startupMs: number | null;
  points: PointResult[];
  error: string | null;
}

const dir = process.argv[2];
if (!dir) throw new Error("Usage: summarize.ts <run dir>");
const sessions: SessionRecord[] = readdirSync(dir)
  .filter((name) => /^[A-Z]-\d+\.json$/u.test(name))
  .map((name) => JSON.parse(readFileSync(join(dir, name), "utf8")));
const MiB = (bytes: number) => bytes / 2 ** 20;
const median = (values: number[]) => {
  const sorted = [...values].sort((a, b) => a - b);
  if (sorted.length === 0) return Number.NaN;
  const middle = Math.floor(sorted.length / 2);
  return sorted.length % 2 ? (sorted[middle] ?? Number.NaN) : ((sorted[middle - 1] ?? 0) + (sorted[middle] ?? 0)) / 2;
};
const fmt = (value: number) => (Number.isNaN(value) ? "-" : value.toFixed(0));
const POINTS = ["idle60", "turn", "browser", "velm", "idle10m"];
const variants = [...new Set(sessions.map((session) => session.variant))].sort();

/** Folds process kinds into groups for the breakdown table. */
function group(kind: string): string {
  if (kind.startsWith("electron-utility:")) return `electron ${kind.slice("electron-utility:".length)}`;
  if (kind.startsWith("electron-")) return kind.replace("electron-", "electron ");
  if (kind.startsWith("cft-")) return "headless Chromium of the Rust browser host";
  if (kind.startsWith("rust:")) return kind.slice(5);
  return kind;
}

const lines: string[] = [];
lines.push(`# RAM run ${dir}`, "");
lines.push("## Totals (median of runs; MiB; footprint = sum of phys_footprint, rss = sum of RSS)", "");
lines.push(`| app | startup ms | ${POINTS.map((point) => `${point} fp / rss`).join(" | ")} |`);
lines.push(`|---|---|${POINTS.map(() => "---").join("|")}|`);
for (const variant of variants) {
  const runs = sessions.filter((session) => session.variant === variant);
  const cells = POINTS.map((point) => {
    const ok = runs
      .map((session) => session.points.find((entry) => entry.point === point))
      .filter((entry): entry is PointResult => entry?.status === "ok" && entry.sample !== null);
    if (ok.length === 0) {
      const any = runs.map((session) => session.points.find((entry) => entry.point === point)).find(Boolean);
      return any ? `${any.status}` : "-";
    }
    const fp = median(ok.map((entry) => MiB(entry.sample?.totals.footprintBytes ?? 0)));
    const rss = median(ok.map((entry) => MiB(entry.sample?.totals.rssBytes ?? 0)));
    const all = ok.map((entry) => fmt(MiB(entry.sample?.totals.footprintBytes ?? 0))).join(", ");
    return `${fmt(fp)} / ${fmt(rss)} (n=${ok.length}: ${all})`;
  });
  const startup = median(runs.map((session) => session.startupMs ?? Number.NaN).filter((v) => !Number.isNaN(v)));
  const startups = runs.map((session) => session.startupMs ?? "-").join(", ");
  lines.push(`| ${variant} | ${fmt(startup)} (${startups}) | ${cells.join(" | ")} |`);
}
lines.push("");
lines.push("## Breakdown per process group (median footprint MiB / median RSS MiB, count)", "");
for (const point of POINTS) {
  lines.push(`### ${point}`, "");
  for (const variant of variants) {
    const runs = sessions.filter((session) => session.variant === variant);
    const samples = runs
      .map((session) => session.points.find((entry) => entry.point === point))
      .filter((entry): entry is PointResult => entry?.status === "ok" && entry.sample !== null);
    if (samples.length === 0) continue;
    const groups = new Map<string, Array<{ fp: number; rss: number; count: number }>>();
    for (const entry of samples) {
      const perRun = new Map<string, { fp: number; rss: number; count: number }>();
      for (const proc of entry.sample?.processes ?? []) {
        const name = group(proc.kind);
        const current = perRun.get(name) ?? { fp: 0, rss: 0, count: 0 };
        current.fp += proc.footprintBytes ?? 0;
        current.rss += proc.rssBytes;
        current.count += 1;
        perRun.set(name, current);
      }
      for (const [name, value] of perRun) groups.set(name, [...(groups.get(name) ?? []), value]);
    }
    const rows = [...groups.entries()]
      .map(([name, list]) => ({
        name,
        fp: median(list.map((value) => MiB(value.fp))),
        rss: median(list.map((value) => MiB(value.rss))),
        count: median(list.map((value) => value.count)),
        runs: list.length,
      }))
      .sort((a, b) => b.fp - a.fp);
    lines.push(
      `- ${variant}: ${rows.map((row) => `${row.name} ${fmt(row.fp)}/${fmt(row.rss)} (${row.count}${row.runs < samples.length ? `, in ${row.runs} runs` : ""})`).join("; ")}`,
    );
    const dom = median(samples.map((entry) => entry.dom ?? Number.NaN).filter((v) => !Number.isNaN(v)));
    const categories = new Map<string, number[]>();
    for (const entry of samples) {
      for (const [name, value] of Object.entries(entry.sample?.categories ?? {})) {
        categories.set(name, [...(categories.get(name) ?? []), MiB(value)]);
      }
    }
    const topCategories = [...categories.entries()]
      .map(([name, list]) => ({ name, value: median(list) }))
      .sort((a, b) => b.value - a.value)
      .slice(0, 8);
    lines.push(
      `  - DOM nodes ${fmt(dom)}; top footprint categories (dirty MiB): ${topCategories.map((c) => `${c.name} ${fmt(c.value)}`).join(", ")}`,
    );
  }
  lines.push("");
}
lines.push("## Notes, failures", "");
for (const session of sessions) {
  if (session.error) lines.push(`- ${session.variant}${session.rep}: session error: ${session.error}`);
  for (const entry of session.points) {
    if (entry.status !== "ok" || entry.note)
      lines.push(
        `- ${session.variant}${session.rep} ${entry.point}: ${entry.status}${entry.note ? `: ${entry.note}` : ""}`,
      );
    if (entry.detail) lines.push(`  - detail: ${JSON.stringify(entry.detail).slice(0, 400)}`);
  }
}
writeFileSync(join(dir, "summary.md"), `${lines.join("\n")}\n`);
process.stdout.write(`${lines.join("\n")}\n`);
