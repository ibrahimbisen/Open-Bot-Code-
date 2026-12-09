// biome-ignore-all lint: fixture recorder script, run by hand with bun; it feeds loose JSON to the code under test.
// Records tests/fixtures/tasks.json from the real (now exported) helpers of agent-tasks.ts. Run from the repo root:
//   bun crates/runtime/tools/record-tasks.ts
import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import {
  branchFiles,
  branchTitle,
  cutAnswer,
  isStartedTask,
  messagedTaskResult,
  publicHold,
  runPages,
  startedTaskResult,
  taskReportText,
  taskTitle,
} from "../../../src/backend/agent-tasks/agent-tasks";

const here = dirname(fileURLToPath(import.meta.url));
const out = join(here, "..", "tests", "fixtures");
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
const pick = <T>(r: () => number, list: readonly T[]): T => list[Math.floor(r() * list.length)] as T;
const wellFormed = (value: unknown) => (typeof value === "string" ? value.isWellFormed() : JSON.stringify(value).length > 0);
const words = ["alpha", "Fix the bug", "  spaced  ", "日本語のタイトル", "emoji \u{1F600} here", "x", "", "a\tb", "#", "tail  nb", "﻿bom"];
const text = (r: () => number, max: number) => {
  let s = "";
  const n = Math.floor(r() * max);
  for (let i = 0; i < n; i++) s += pick(r, words) + pick(r, [" ", "\n", "", "  \n  ", "\r\n"]);
  return s;
};

const record = <I, O>(list: { input: I; result: O }[], input: I, fn: () => O) => {
  const result = fn();
  if (wellFormed(result)) list.push({ input, result });
};

// branchTitle
const branchTitles: any[] = [];
for (let seed = 1; seed <= 300; seed++) {
  const r = rng(seed);
  const source = pick(r, ["Plan", "", "x".repeat(130), "é".repeat(114), "é".repeat(115), "a".repeat(114), "a".repeat(115), "Chat \u{1F600}", "日本語".repeat(40)]);
  const room = 114;
  const root = source.length > room ? `${source.slice(0, room - 1)}…` : source;
  const titles: string[] = [];
  const n = Math.floor(r() * 6);
  for (let i = 0; i < n; i++)
    titles.push(pick(r, [`${root} #${Math.floor(r() * 12)}`, `${root} #12345`, `${root} #0`, `${root} #`, `${root}#3`, "other #4", `${root} #7x`, `${root} #٣`, `${root} #${Math.floor(r() * 9999)}`, ""]));
  record(branchTitles, { sourceTitle: source, titles }, () => branchTitle(source, titles));
}

// taskReportText, cutAnswer
const task = (r: () => number) => ({
  taskId: "t1", agentId: "a", threadId: "th", origin: pick(r, ["agent", "user", "routine"]),
  title: pick(r, ["Title", "", "日本語"]), titleSource: "auto", outcome: null,
  error: pick(r, [null, "boom", "e".repeat(700), "", "ok \u{1F600}".repeat(120)]),
  createdAt: "2026-01-01T00:00:00.000Z", updatedAt: "2026-01-01T00:00:00.000Z", closedAt: null,
  branch: pick(r, [null, { sourceThreadId: "s", sourceMessageId: "m", throughMessageId: "m2" }]),
  routineId: pick(r, [null, null, "rt"]),
});
const reports: any[] = [];
for (let seed = 1; seed <= 70; seed++) {
  const r = rng(1000 + seed);
  const t = task(r);
  const status = pick(r, ["completed", "failed", "cancelled", ""]);
  const answer = pick(r, [null, "", "   ", "\n\t", "answer", "  padded answer \n", "a".repeat(5990 + Math.floor(r() * 30)), "b".repeat(6001), "x\u{1F600}".repeat(1500), text(r, 20)]);
  record(reports, { task: t, status, answer }, () => taskReportText(t as never, status, answer));
}
const cuts: any[] = [];
for (const len of [0, 1, 5999, 6000, 6001, 6002, 7000]) record(cuts, { answer: "z".repeat(len) }, () => cutAnswer("z".repeat(len)));
for (const a of ["é".repeat(6001), "日".repeat(6000), "日".repeat(6001), `${"a".repeat(5999)}\u{1F600}`, `${"a".repeat(5998)}\u{1F600}x`]) record(cuts, { answer: a }, () => cutAnswer(a));

// taskTitle
const titles: any[] = [];
const refs = ["@[file.png](attachment:id1)", "@[a b](attachment:x)", "@[](attachment:x)", "@[n](attachment:)", "@[bad\n](attachment:x)", "@[n](attachment:a)b)", "@[x](attachment:y)@[z](attachment:w)"];
for (let seed = 1; seed <= 300; seed++) {
  const r = rng(5000 + seed);
  let s = "";
  const n = Math.floor(r() * 5);
  for (let i = 0; i < n; i++) s += pick(r, [...words, ...refs, "x".repeat(130), "y".repeat(119), "z".repeat(120), "é".repeat(121)]) + pick(r, ["\n", " ", "", "\n\n", "\r\n"]);
  record(titles, { text: s }, () => taskTitle(s));
}

// started / messaged results, isStartedTask
const results: any[] = [];
for (let seed = 1; seed <= 50; seed++) {
  const r = rng(9000 + seed);
  const t = task(r);
  const waiting = Array.from({ length: Math.floor(r() * 4) }, () => pick(r, ["Ann", "bob", "日本", "C-3"]));
  record(results, { kind: "started", task: t, waiting }, () => startedTaskResult(t as never, waiting));
  const running = r() < 0.5;
  record(results, { kind: "messaged", task: t, running }, () => messagedTaskResult(t as never, running));
}
const started: any[] = [];
for (let seed = 1; seed <= 60; seed++) {
  const t = task(rng(12000 + seed));
  record(started, { task: t }, () => isStartedTask(t as never));
}
const holds: any[] = [];
for (const reason of [null, "providers-not-ready", "provider-start", "task-limit", "agent-client-changing", "provider-cli-replaced", "endpoint-reload", "usage-limit", "machine", "one-turn", "sign-in", "other", "", "Usage-Limit"])
  record(holds, { reason }, () => publicHold(reason));

// runPages, branchFiles
const att = (r: () => number, i: number) => ({ id: `att${i}`, name: `f${i}`, mimeType: pick(r, ["text/html", "text/html; charset=utf-8", " TEXT/HTML ", "image/png", "application/json"]), size: i });
const pages: any[] = [];
const files: any[] = [];
for (let seed = 1; seed <= 200; seed++) {
  const r = rng(20000 + seed);
  const messages: any[] = [];
  const n = Math.floor(r() * 9);
  for (let i = 0; i < n; i++) {
    const m: any = { id: `m${i}`, author: pick(r, ["user", "agent", "system", "tool", "user"]), text: pick(r, ["p1", "p2", "p3", "same"]) };
    if (r() < 0.6) m.itemType = pick(r, ["visual-reply:", "visual-reply:300", "visual-reply:99999", "other", "visual-reply:x"]);
    if (r() < 0.8) m.attachments = Array.from({ length: pick(r, [0, 1, 1, 1, 2]) }, (_, k) => att(r, i * 10 + k));
    if (r() < 0.2) m.voiceRecording = att(r, 900 + i);
    messages.push(m);
  }
  record(pages, { messages }, () => runPages(messages));
  record(files, { messages }, () => branchFiles(messages));
}

writeFileSync(join(out, "tasks.json"), `${JSON.stringify({ branchTitles, reports, cuts, titles, results, started, holds, pages, files })}\n`);
console.log({ branchTitles: branchTitles.length, reports: reports.length, cuts: cuts.length, titles: titles.length, results: results.length, started: started.length, holds: holds.length, pages: pages.length, files: files.length });
