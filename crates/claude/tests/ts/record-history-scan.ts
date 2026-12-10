// biome-ignore-all lint: recorder script, run by hand with bun; it feeds loose values to the code under test.
// Records tests/fixtures/history-scan.json from the REAL TypeScript `claudeHistoryReader` (src/backend/claude-history.ts):
// each scenario writes a transcript under a temp Claude config folder, then reads it (items full or none, resume keys,
// a consumer that stops early). The Rust test (tests/history_scan.rs) replays the same steps.
// Run (Node 24, for node:sqlite): bun crates/claude/tests/ts/record-history-scan.ts
import { appendFileSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { Effect } from "effect";
import { BUILTIN_TOOL_CATALOG } from "../../../../src/backend/agent/tool-catalog";
import { claudeHistoryReader, sanitizeProjectPath } from "../../../../src/backend/claude-history";

const CWD = "/work/proj";
const THREAD = "thread-1";
const bridged = BUILTIN_TOOL_CATALOG[0]!.name;

let clock = Date.parse("2026-01-02T03:04:05.000Z");
let counter = 0;
const id = (prefix: string) => `${prefix}-${++counter}`;
const at = () => new Date((clock += 1_000)).toISOString();
type Line = Record<string, unknown>;
let last: string | null = null;
const record = (fields: Line): Line => {
  const uuid = (fields.uuid as string | undefined) ?? id("u");
  const line = { parentUuid: last, sessionId: "s1", timestamp: at(), ...fields, uuid };
  last = uuid;
  return line;
};
const user = (content: unknown, extra: Line = {}) =>
  record({ type: "user", message: { role: "user", content }, ...extra });
const assistant = (content: unknown[], extra: Line = {}) =>
  record({ type: "assistant", message: { role: "assistant", model: "claude", content }, ...extra });
const text = (value: string) => ({ type: "text", text: value });
const jsonl = (lines: Line[], end = "\n") => lines.map((line) => JSON.stringify(line)).join("\n") + end;
const reset = () => {
  last = null;
};

interface Read {
  items: "full" | "none";
  resumeKey?: string;
  stopAfter?: number;
  cwd?: string | null;
  threadId?: string;
}
type Step = { write: string } | { append: string } | { read: Read } | { remove: true };
interface Scenario {
  name: string;
  project?: string;
  steps: Step[];
}

const scenarios: Scenario[] = [];

reset();
const basic = [
  user("Hello there"),
  assistant([text("Let me look."), { type: "tool_use", id: "t1", name: "Read", input: { file: "a" } }]),
  user([{ type: "tool_result", tool_use_id: "t1", content: "file text" }]),
  assistant([text("Before."), { type: "thinking", thinking: "Hmm." }, text("The answer.")]),
  user([text("Second question")]),
  assistant([{ type: "thinking", thinking: "Think." }, text("Short.")]),
  assistant([text("Final second.")]),
];
scenarios.push({
  name: "basic",
  steps: [
    { write: jsonl(basic) },
    { read: { items: "full" } },
    { read: { items: "none" } },
    { read: { items: "full", stopAfter: 1 } },
  ],
});

reset();
const first = [user("One"), assistant([text("A1")])];
const second = [user("Two"), assistant([text("A2")])];
const third = [user("Three"), assistant([text("A3")])];
scenarios.push({
  name: "resume",
  steps: [
    { write: jsonl(first) },
    { read: { items: "full", resumeKey: "k" } },
    { append: jsonl(second) },
    { read: { items: "full", resumeKey: "k" } },
    { append: jsonl(third) },
    { read: { items: "full", resumeKey: "other" } },
    { read: { items: "full", resumeKey: "k" } },
    { read: { items: "full", resumeKey: "k" } },
  ],
});

reset();
const partialA = user("Partial start");
const partialB = assistant([text("Partial answer")]);
const partialText = JSON.stringify(partialB);
scenarios.push({
  name: "partial-line",
  steps: [
    { write: `${JSON.stringify(partialA)}\n${partialText.slice(0, 20)}` },
    { read: { items: "full" } },
    { append: `${partialText.slice(20)}\n` },
    { read: { items: "full" } },
  ],
});

reset();
const before = [user("Old question"), assistant([text("Old answer")])];
const anchor = record({ type: "system", subtype: "compact_boundary", compactMetadata: {} });
const summary = user(
  "This session is being continued from a previous conversation that ran out of context. Summary...",
);
const kept = [user("After compaction"), assistant([text("New answer")])];
scenarios.push({
  name: "compaction",
  steps: [
    { write: jsonl([...before, anchor, summary, ...kept]) },
    { read: { items: "full" } },
    { read: { items: "none" } },
  ],
});

reset();
const segHead = user("Kept head");
const segTail = assistant([text("Kept tail")]);
last = null;
const boundary = record({
  type: "system",
  subtype: "compact_boundary",
  compactMetadata: { preservedSegment: { headUuid: segHead.uuid, anchorUuid: "anchor-x", tailUuid: segTail.uuid } },
  uuid: "anchor-x",
});
const afterSeg = record({ type: "user", message: { role: "user", content: "After segment" }, parentUuid: "anchor-x" });
const afterSegAnswer = assistant([text("Segment answer")]);
scenarios.push({
  name: "preserved-segment",
  steps: [{ write: jsonl([segHead, segTail, boundary, afterSeg, afterSegAnswer]) }, { read: { items: "full" } }],
});

reset();
const p1 = user("Pm one");
const p2 = assistant([text("Pm two")]);
last = null;
const pAnchor = record({
  type: "system",
  subtype: "compact_boundary",
  uuid: "p-anchor",
  compactMetadata: { preservedMessages: { uuids: [p1.uuid, p2.uuid], anchorUuid: "p-anchor" } },
});
const pNext = record({ type: "user", message: { role: "user", content: "Pm next" }, parentUuid: "p-anchor" });
const pAns = assistant([text("Pm answer")]);
scenarios.push({
  name: "preserved-messages",
  steps: [{ write: jsonl([p1, p2, pAnchor, pNext, pAns]) }, { read: { items: "full" } }],
});

reset();
const root = user("Branch root");
const answerA = assistant([text("Branch A")]);
last = root.uuid as string;
const answerB = assistant([text("Branch B")]);
const side = record({ type: "assistant", isSidechain: true, message: { role: "assistant", content: [text("side")] } });
const meta = record({ type: "user", isMeta: true, message: { role: "user", content: "meta text" } });
const team = record({ type: "assistant", teamName: "t", message: { role: "assistant", content: [text("team")] } });
scenarios.push({
  name: "branches",
  steps: [{ write: jsonl([root, answerA, answerB, side, meta, team]) }, { read: { items: "full" } }],
});

reset();
const marker = [
  user("Real start"),
  assistant([text("Working")]),
  user("[Request interrupted by user]"),
  user("<command-name>/clear</command-name>"),
  assistant([text("No response requested.")], {
    message: { role: "assistant", model: "<synthetic>", content: [text("No response requested.")] },
  }),
  user("<task-notification><task-id>job-7</task-id><status>completed</status></task-notification>", {
    origin: { kind: "task-notification", runId: "run-9" },
  }),
  assistant([text("Task done")]),
  user([text("<codebot_turn_style>\nbe brief\n</codebot_turn_style>"), text("Visible part")]),
  assistant([text("Done.")]),
];
scenarios.push({
  name: "markers",
  steps: [{ write: jsonl(marker) }, { read: { items: "full" } }, { read: { items: "none" } }],
});

reset();
const many: Line[] = [user("Many tools")];
for (let index = 0; index < 60; index += 1) {
  many.push(
    assistant([
      {
        type: "tool_use",
        id: `tc${index}`,
        name: index === 0 ? "mcp__codebot__tool_call" : "Bash",
        input: { name: bridged },
      },
    ]),
  );
  many.push(
    user([{ type: "tool_result", tool_use_id: `tc${index}`, content: [text(`out ${index}`), { type: "image" }] }]),
  );
}
many.push(assistant([text("All done")]));
scenarios.push({
  name: "many-items",
  steps: [{ write: jsonl(many) }, { read: { items: "full" } }, { read: { items: "full", stopAfter: 1 } }],
});

reset();
const crlf = [user("Windows line"), assistant([text("CRLF answer")])];
scenarios.push({
  name: "crlf",
  steps: [{ write: crlf.map((line) => JSON.stringify(line)).join("\r\n") + "\r\n" }, { read: { items: "full" } }],
});

reset();
const firstFile = [user("Before rewrite"), assistant([text("Old")])];
reset();
const secondFile = [user("New file"), assistant([text("New")])];
scenarios.push({
  name: "rewrite",
  steps: [
    { write: jsonl(firstFile) },
    { read: { items: "full" } },
    { write: jsonl(secondFile) },
    { read: { items: "full" } },
    { remove: true },
    { read: { items: "full" } },
  ],
});

reset();
scenarios.push({
  name: "other-project",
  project: "-elsewhere",
  steps: [
    { write: jsonl([user("Found elsewhere"), assistant([text("Yes")])]) },
    { read: { items: "full" } },
    { read: { items: "full", cwd: null } },
  ],
});

reset();
scenarios.push({
  name: "junk-lines",
  steps: [
    {
      write: `not json\n{"type":"user"}\n${JSON.stringify(user("Valid"))}\n{"uuid":"x","type":"other"}\n\n${JSON.stringify(assistant([text("Fine")]))}\n`,
    },
    { read: { items: "full" } },
  ],
});

reset();
const dupe = user("Dupe");
scenarios.push({
  name: "duplicate-uuid",
  steps: [{ write: jsonl([dupe, assistant([text("First")]), dupe]) }, { read: { items: "full" } }],
});

const results = [];
for (const scenario of scenarios) {
  const folder = mkdtempSync(join(tmpdir(), "claude-history-rec-"));
  const config = join(folder, "config");
  const index = join(folder, "index");
  const project = scenario.project ?? sanitizeProjectPath(CWD);
  const projectFolder = join(config, "projects", project);
  mkdirSync(projectFolder, { recursive: true });
  const file = join(projectFolder, `${THREAD}.jsonl`);
  const reader = claudeHistoryReader({ configDirectory: config, indexDirectory: index });
  const steps = [];
  for (const step of scenario.steps) {
    if ("write" in step) {
      writeFileSync(file, step.write);
      steps.push(step);
    } else if ("append" in step) {
      appendFileSync(file, step.append);
      steps.push(step);
    } else if ("remove" in step) {
      rmSync(file, { force: true });
      steps.push(step);
    } else {
      const fragments: unknown[] = [];
      const request = {
        threadId: step.read.threadId ?? THREAD,
        ...(step.read.cwd === null ? {} : { cwd: step.read.cwd ?? CWD }),
        items: step.read.items,
        ...(step.read.resumeKey === undefined ? {} : { resumeKey: step.read.resumeKey }),
      };
      const stopAfter = step.read.stopAfter;
      const outcome = await Effect.runPromise(
        Effect.result(
          reader(request, (fragment) =>
            Effect.sync(() => {
              fragments.push(JSON.parse(JSON.stringify(fragment)));
              return stopAfter === undefined || fragments.length < stopAfter;
            }),
          ),
        ),
      );
      steps.push({
        read: { ...step.read, cwd: step.read.cwd === null ? null : (step.read.cwd ?? CWD) },
        fragments,
        error: outcome._tag === "Failure" ? String((outcome.failure as { message?: string }).message) : null,
      });
    }
  }
  rmSync(folder, { recursive: true, force: true });
  results.push({ name: scenario.name, project, steps });
}
const out = new URL("../fixtures/history-scan.json", import.meta.url);
await Bun.write(out, `${JSON.stringify({ thread: THREAD, bridgedInput: bridged, scenarios: results }, null, 2)}\n`);
console.log("wrote", out.pathname, results.length, "scenarios");
