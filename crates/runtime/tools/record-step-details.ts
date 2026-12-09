// biome-ignore-all lint: fixture recorder script, run by hand with bun; it feeds loose JSON to the code under test.
// Records tests/fixtures/step-details.json from the real line-diff.ts and turn-step-details.ts (redaction is the real
// redactText). Run from the repo root:  bun crates/runtime/tools/record-step-details.ts
import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { redactText } from "@codebot/logging";
import { addedLines, lineDiff } from "../../../src/backend/agent/line-diff";
import { stepDetail, stepDetailBytes, stepInputParts, withinTurnBudget } from "../../../src/backend/agent/turn-step-details";

const out = join(dirname(fileURLToPath(import.meta.url)), "..", "tests", "fixtures");
mkdirSync(out, { recursive: true });

function rng(seed: number) {
  let a = seed >>> 0;
  return () => {
    a = (a + 0x6d2b79f5) >>> 0;
    let t = a;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}
const pick = <T>(r: () => number, l: readonly T[]): T => l[Math.floor(r() * l.length)] as T;
const maybe = <T>(r: () => number, p: number, v: () => T): T | undefined => (r() < p ? v() : undefined);

const SECRETS = ["sk-ant-api03-" + "x".repeat(40), "password=hunter2", "ghp_" + "G".repeat(36), "Bearer abcdefghijklmnop"];
const WORDS = ["alpha", "beta", "gamma", "delta", "", "  indented", "\ttab", "x = 1;", "}", "{", "return y;", "日本語", "\u{1F600}", "end"];
const lines = (r: () => number, n: number) => Array.from({ length: n }, () => pick(r, WORDS));
function text(r: () => number): string {
  const k = r();
  if (k < 0.012) return "q".repeat(pick(r, [2100, 8100, 9000, 20000]));
  if (k < 0.02) return `${"é".repeat(1999)}\u{1F600}tail`;
  if (k < 0.03) return `${"w".repeat(7999)}\u{1F600}${"v".repeat(30)}`;
  if (k < 0.06) return `${"\n".repeat(r() < 0.5 ? 3 : 0)}  ${SECRETS[Math.floor(r() * SECRETS.length)]}  \n  `;
  const sep = pick(r, ["\n", "\n", "\r\n"]);
  return lines(r, Math.floor(r() * 14)).join(sep) + pick(r, ["", "\n", "\r\n", sep]);
}
function mutateText(r: () => number, base: string): string {
  const ls = base.split("\n");
  for (let i = 0; i < Math.floor(r() * 4); i++) {
    const at = Math.floor(r() * (ls.length + 1));
    const op = r();
    if (op < 0.4) ls.splice(at, 1);
    else if (op < 0.7) ls.splice(at, 0, pick(r, WORDS));
    else ls[at] = pick(r, WORDS);
  }
  return ls.join("\n");
}

const diffs: any[] = [];
for (let seed = 1; seed <= 200; seed++) {
  const r = rng(seed * 31);
  const before = r() < 0.15 ? "" : text(r);
  const after = r() < 0.1 ? "" : r() < 0.7 ? mutateText(r, before) : text(r);
  diffs.push({ before, after, diff: lineDiff(before, after), added: addedLines(after) });
}

const PATHS = ["a.ts", "src/b.rs", "", `${"d/".repeat(300)}long.ts`, "x\u{1F600}y"];
const diffItems = () => ({ type: "diff", path: "p.ts", oldText: "a\nb", newText: "a\nc" });

function makeItem(r: () => number): any {
  const item: any = {};
  const set = (k: string, v: any) => v !== undefined && (item[k] = v);
  set("command", maybe(r, 0.2, () => pick(r, ["ls -la", "echo " + SECRETS[2], "", "x".repeat(2100)])));
  set("query", maybe(r, 0.1, () => pick(r, ["react", ""])));
  set("pattern", maybe(r, 0.05, () => "*.ts"));
  set("url", maybe(r, 0.05, () => "https://example.com"));
  set("path", maybe(r, 0.05, () => pick(r, ["a/b", ""])));
  const inputKind = r();
  const edit = () => {
    const before = text(r);
    const o: any = {};
    o[pick(r, ["old_string", "oldString", "old_str", "oldText", "old_text"])] = before;
    if (r() < 0.9) o[pick(r, ["new_string", "newString", "new_str", "newText", "new_text"])] = r() < 0.7 ? mutateText(r, before) : text(r);
    return o;
  };
  let input: any;
  if (inputKind < 0.3) input = { [pick(r, ["file_path", "filePath", "path", "target_file", "notebook_path", "filename"])]: pick(r, PATHS), ...edit(), ...(r() < 0.3 ? { edits: [edit(), edit(), 5, null] } : {}) };
  else if (inputKind < 0.45) input = { file_path: pick(r, PATHS), [pick(r, ["content", "file_text", "contents", "new_content"])]: text(r) };
  else if (inputKind < 0.6) input = { a: 1, b: [1, 2], c: { d: "e" }, cmd: pick(r, ["x", SECRETS[1]]), ...(r() < 0.3 ? {} : { z: null }) };
  else if (inputKind < 0.7) input = pick(r, ["  plain text  ", "{not json", JSON.stringify({ file_path: "j.ts", old_string: "a", new_string: "b" }), "", "  ", "{}", "[1]", ["x", 2], [], { }]);
  else input = undefined;
  if (input !== undefined) item[pick(r, ["detailInput", "arguments", "arguments"])] = input;
  if (r() < 0.2) item.detailInput = pick(r, [undefined, "", { q: 1 }]);
  if (r() < 0.25) item.changes = Array.from({ length: Math.floor(r() * 12) }, () => pick(r, [{ path: "c.ts", diff: "@@\n-a\n+b\n" }, { path: 5, diff: "d" }, { diff: "" }, { path: "z", diff: "x".repeat(r() < 0.1 ? 17000 : 20) }, "s", {}]));
  if (r() < 0.2) item.detailResult = pick(r, [
    { structuredPatch: [{ oldStart: 1, oldLines: 2, newStart: "3", newLines: [4], lines: [" a", "-b", "+c"] }, { lines: [] }, { oldStart: "x", lines: ["+q"] }, "s"], filePath: pick(r, PATHS) },
    { structuredPatch: [{ oldStart: 1.5, oldLines: null, newStart: true, newLines: "0x10", lines: ["+q"] }] },
    { structuredPatch: [] }, "s", 5, null, { filePath: "f" },
  ]);
  if (r() < 0.2) item.detailContent = pick(r, [[diffItems()], [{ type: "diff", path: "n.ts", newText: "x\ny" }], [{ type: "diff", oldText: "", newText: "" }], [{ type: "other" }, 5], "s", [{ type: "diff", path: "q", oldText: "a", newText: "a" }]]);
  if (r() < 0.55) for (const key of ["error", "aggregatedOutput", "stderr", "message", "output", "text", "content", "contentItems", "result"]) if (r() < 0.15) item[key] = resultTree(r);
  return item;
}
function resultTree(r: () => number, depth = 0): any {
  const k = r();
  if (depth === 0 && r() < 0.03) return text(r);
  if (depth > 5 || k < 0.35) return pick(r, ["ok", "  padded  ", "", "line1\nline2", "日本語", `failed with ${SECRETS[Math.floor(r() * SECRETS.length)]} here`]);
  if (k < 0.55) return Array.from({ length: Math.floor(r() * 3) }, () => resultTree(r, depth + 1));
  if (k < 0.65) return pick(r, [5, null, true]);
  const o: any = {};
  for (const key of ["error", "aggregatedOutput", "stderr", "message", "output", "text", "content", "contentItems", "result", "other"]) if (r() < 0.2) o[key] = resultTree(r, depth + 1);
  return o;
}

const ACTIVITIES = ["editing", "editing", "running", "reading", "searching", "thinking"];
const cases: any[] = [];
let details = 0, withDiffs = 0, truncated = 0, budget = 0;
for (let seed = 1; seed <= 400; seed++) {
  const r = rng(seed * 57);
  const item = makeItem(r);
  const filePaths = r() < 0.3 ? pick(r, [["a.ts", 5, "b.ts"], [], ["z"], [null], [`${"p/".repeat(300)}x`]]) : [];
  const activity = pick(r, ACTIVITIES);
  const parts = stepInputParts(item, activity as never, filePaths, redactText);
  let started: any = undefined;
  if (r() < 0.5) started = stepInputParts(makeItem(rng(seed * 99)), activity as never, [], redactText);
  const detail = stepDetail(`s${seed}`, item, activity as never, started, filePaths, redactText);
  const used = pick(r, [0, 0, 100, 511_000, 600_000]);
  const c: any = { item, activity, filePaths, parts, started: started ?? null, detail, used };
  if (detail) {
    details++;
    c.bytes = stepDetailBytes(detail);
    c.budget = withinTurnBudget(detail, used);
    if (parts.diffs) withDiffs++;
    if (detail.outputTruncated || detail.inputTruncated) truncated++;
    if (JSON.stringify(c.budget) !== JSON.stringify(detail)) budget++;
  }
  cases.push(c);
}
writeFileSync(join(out, "step-details.json"), `${JSON.stringify({ diffs, cases })}\n`);
console.log(JSON.stringify({ diffs: diffs.length, nonEmptyDiffs: diffs.filter((d) => d.diff).length, cases: cases.length, details, withDiffs, truncated, budget }));
