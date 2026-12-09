// biome-ignore-all lint: fixture recorder script, run by hand with bun.
// Handoff-history recorder (RT-C). Records tests/fixtures/handoff-history.json from the REAL src/backend/agent/handoff-history.ts:
// histories read through a fake database (the calls are logged), then every renderer and digest helper with its output.
// Rust replays the file in tests/thread_lifecycle.rs. Run from the repo root:  bun crates/runtime/tools/record-handoff-history.ts
import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const out = join(dirname(fileURLToPath(import.meta.url)), "..", "tests", "fixtures");
mkdirSync(out, { recursive: true });

const h = await import("../../../src/backend/agent/handoff-history");

const BASE = Date.parse("2026-02-01T10:00:00.000Z");
const iso = (i: number) => new Date(BASE + i * 1000).toISOString();
const msg = (i: number, author: string, text: string, extra: Record<string, unknown> = {}) => ({
  id: `m${String(i).padStart(4, "0")}`,
  author,
  source: author === "user" ? "user" : "agent",
  status: "completed",
  createdAt: iso(i),
  text,
  ...extra,
});
const filler = (n: number, seed: string) => {
  let text = "";
  while (text.length < n) text += `${seed} line ${text.length}. `;
  return text.slice(0, n);
};
const emoji = (n: number) => "a\u{1F600}b".repeat(Math.ceil(n / 4)).slice(0, n);

interface Database {
  messages: any[];
  resetMessageId: string | null;
}
const reads: any[] = [];
function database(db: Database): any {
  return {
    readAgentHistory: (agentId: string, threadId: string, sel: any) => {
      let list = [...db.messages].reverse();
      if (sel.author) list = list.filter((m) => m.author === sel.author);
      if (sel.before) {
        const at = list.findIndex((m) => m.id === sel.before);
        list = at < 0 ? [] : list.slice(at + 1);
      }
      const page = { messages: list.slice(0, sel.limit).map((message) => ({ message })), resetMessageId: db.resetMessageId };
      reads.push({ a: [agentId, threadId, sel], r: page });
      return page;
    },
  };
}

const names = { a1: "Mia", a2: "Noah" };
const nameMap = new Map(Object.entries(names));

const histories: Record<string, Database & { names?: Record<string, string> }> = {
  short: {
    messages: [
      msg(1, "user", "Please fix the login bug."),
      msg(2, "assistant", "I found it in auth.ts and fixed the check.", { senderAgentId: "a1" }),
      msg(3, "user", "Thanks. Now add a test.", { attachments: [{ id: "f1", name: "spec.md", mimeType: "text/markdown", size: 1234, path: "/tmp/spec.md" }] }),
      msg(4, "assistant", "Added tests/login.test.ts. See <attachment:f1>.", { senderAgentId: "zz" }),
    ],
    resetMessageId: null,
  },
  reset: { messages: [msg(1, "user", "First"), msg(2, "assistant", "Second")], resetMessageId: "m0002" },
  empty: { messages: [], resetMessageId: null },
  long: {
    messages: Array.from({ length: 120 }, (_, i) => msg(i + 1, i % 2 ? "assistant" : "user", filler(1200 + (i % 7) * 400, `msg${i}`))),
    resetMessageId: null,
  },
  huge: {
    messages: [msg(1, "user", filler(40000, "start")), msg(2, "assistant", filler(30000, "answer")), msg(3, "user", filler(500, "short")), msg(4, "assistant", filler(9000, "tail"))],
    resetMessageId: null,
  },
  emoji: {
    messages: [msg(1, "user", emoji(9001)), msg(2, "assistant", emoji(700)), msg(3, "user", emoji(8001)), msg(4, "assistant", emoji(1203)), msg(5, "user", "plain")],
    resetMessageId: null,
  },
  secrets: {
    messages: [msg(1, "user", "My key is OPENAI_API_KEY=sk-abcdefghijklmnopqrstuvwxyz0123456789ABCD and password: hunter2hunter2"), msg(2, "assistant", "Do not share Bearer abcdefghijklmnopqrstuvwxyz0123456789 again.")],
    resetMessageId: null,
  },
  steps: {
    messages: Array.from({ length: 12 }, (_, i) => msg(i + 1, i % 2 ? "assistant" : "user", `Message ${i + 1} ${filler(300, "body")}`)),
    resetMessageId: null,
  },
};

const stepSets: Record<string, Record<string, string>> = {
  none: {},
  some: { m0002: "Ran tests; 3 passed.", m0004: "Edited auth.ts" },
  many: Object.fromEntries(Array.from({ length: 12 }, (_, i) => [`m${String(i + 1).padStart(4, "0")}`, filler(700, `step${i}`)])),
  one: { m0001: filler(2500, "single") },
};

const cases: any[] = [];
for (const [name, db] of Object.entries(histories)) {
  reads.length = 0;
  const history = h.readHandoffHistory(database(db) as any, "a1", "t1", nameMap);
  const readLog = [...reads];
  const renders: any[] = [];
  for (const options of [{}, { branch: true }, { earlierChat: true }, { branch: true, earlierChat: true }]) {
    for (const stepName of ["none", "some", "many", "one"]) {
      let result: any;
      try {
        result = { ok: h.renderProviderHandoff(history as any, nameMap, new Map(Object.entries(stepSets[stepName])), options) };
      } catch (error: any) {
        result = { error: String(error.message) };
      }
      renders.push({ kind: "provider", options, steps: stepName, ...result });
    }
  }
  const earlier = histories.short;
  reads.length = 0;
  const runs = h.readHandoffHistory(database(earlier) as any, "a1", "t2", nameMap);
  for (const withRuns of [false, true]) renders.push({ kind: "routine", withRuns, ok: h.renderRoutineHandoff(history as any, nameMap, withRuns ? (runs as any) : undefined) });
  cases.push({ name, names, messages: db.messages, resetMessageId: db.resetMessageId, reads: readLog, history, runs, renders });
}

// earlier-chat checks
const earlierChecks: any[] = [];
for (const [reset, rows] of [[null, 0], ["m0002", 0], ["m0002", 1]] as const) {
  reads.length = 0;
  const db: any = { readAgentHistory: (a: string, t: string, sel: any) => { const page = { messages: Array.from({ length: rows }, () => ({ message: msg(1, "user", "x") })), resetMessageId: null }; reads.push({ a: [a, t, sel], r: page }); return page; } };
  earlierChecks.push({ reset, rows, out: h.hasEarlierChat(db, "a1", "t1", reset), reads: [...reads] });
}

// digests
const digestCases: any[] = [];
let packet: string | undefined;
const runsList: [string, string][] = [
  ["Daily report", "Done: 3 items.\n"],
  ["Backup", filler(3000, "long")],
  ["Backup", `  ${emoji(1700)}  `],
  ["Weekly", filler(1500, "w")],
  ["Weekly", "Short answer"],
  ["Key", "token sk-abcdefghijklmnopqrstuvwxyz0123456789ABCD leaked"],
  ["Last", filler(1400, "last")],
];
digestCases.push({ existing: null, name: "x", answer: "first", out: h.appendRoutineDigest(undefined, "x", "first") });
const base = h.renderProviderHandoff(h.readHandoffHistory(database(histories.short) as any, "a1", "t1", nameMap) as any, nameMap, new Map(), {})!;
for (const start of [undefined, base, "not a packet"]) {
  packet = start;
  for (const [name, answer] of runsList) {
    const out = h.appendRoutineDigest(packet, name, answer);
    digestCases.push({ existing: packet ?? null, name, answer, out });
    packet = out;
  }
}
const finals = digestCases.map((c) => c.out);
const unsent: any[] = [];
const samples: (string | undefined)[] = [undefined, "plain text", base, ...finals.slice(0, 8)];
for (const current of samples) for (const sent of samples) if (current !== undefined) unsent.push({ current, sent: sent ?? null, out: h.unsentHandoff(current, sent) ?? null });
const hasHistory = [...samples, "", `Continue this CodeBot conversation.`].filter((s) => s !== undefined).map((s) => ({ text: s, out: h.handoffHasHistory(s as string) }));
const newChat = h.renderProviderHandoff({ recent: [], latest: [], hasOlder: false, resetMessageId: null } as any, nameMap, new Map(), { earlierChat: true });
hasHistory.push({ text: newChat!, out: h.handoffHasHistory(newChat!) });

writeFileSync(join(out, "handoff-history.json"), JSON.stringify({ cases, earlierChecks, digestCases, unsent, hasHistory }));
console.log(`wrote handoff-history.json ${cases.length} histories, ${cases.reduce((n, c) => n + c.renders.length, 0)} renders, ${digestCases.length} digests, ${unsent.length} unsent, ${hasHistory.length} checks`);
