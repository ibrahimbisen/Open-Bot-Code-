// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: fixtures are plain JSON recorded from the TS code.
// Records (RECORD_CLAUDE_HISTORY=1) or verifies crates/claude/tests/fixtures/history.json, the golden for the Rust
// `history` module (message -> turn fragments, helpers, task turn id).
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { Effect } from "effect";
import { describe, expect, it, vi } from "vitest";
import {
  claudeHistoryFromMessages,
  claudeTaskTurnId,
  isClaudeNoResponsePlaceholder,
} from "../../backend/claude-history";
import {
  isClaudeCompactionSummary,
  isClaudeInterruptMarker,
  isClaudeLocalCommand,
  isClaudeTaskNotification,
} from "../../backend/conversation-snapshots";

const FIXTURE = join(__dirname, "../../../crates/claude/tests/fixtures/history.json");
vi.setConfig({ testTimeout: 60_000 });

const text = (t: string) => ({ type: "text", text: t });
const user = (uuid: string, content: unknown, timestamp?: string) => ({
  type: "user",
  uuid,
  session_id: "s",
  parent_tool_use_id: null,
  parent_agent_id: null,
  message: { role: "user", content },
  ...(timestamp ? { timestamp } : {}),
});
const assistant = (uuid: string, content: unknown, extra: object = {}, timestamp?: string) => ({
  type: "assistant",
  uuid,
  session_id: "s",
  parent_tool_use_id: null,
  parent_agent_id: null,
  message: { role: "assistant", content, ...extra },
  ...(timestamp ? { timestamp } : {}),
});
const toolUse = (id: string, name: string) => ({ type: "tool_use", id, name, input: {} });
const COMPACT = "This session is being continued from a previous conversation that ran out of context. Summary...";

const CASES: { name: string; messages: unknown[] }[] = [
  { name: "empty", messages: [] },
  {
    name: "simple",
    messages: [
      user("u1", "hello", "2026-01-02T03:04:05.678Z"),
      assistant("a1", [text("hi there")], {}, "2026-01-02T03:04:06.000Z"),
      user("u2", [text("second")]),
      assistant("a2", [text("answer two")]),
    ],
  },
  {
    name: "thinking and tools",
    messages: [
      user("u1", "do it"),
      assistant("a1", [text("before"), { type: "thinking", thinking: "t1" }, text("after")]),
      assistant("a2", [{ type: "thinking", thinking: "t2" }, toolUse("tool1", "Bash")]),
      assistant("a3", [text("mid answer"), toolUse("tool2", "Read")]),
      user("u1b", [{ type: "tool_result", tool_use_id: "tool1", content: "x" }]),
      assistant("a4", [text("final answer")]),
      assistant("a5", [{ type: "thinking", thinking: "t3" }, text("last")]),
    ],
  },
  {
    name: "assistant first and placeholders",
    messages: [
      assistant("a0", [text("orphan")], {}, "bad-time"),
      assistant("a1", [{ type: "text", text: "No response requested." }], { model: "<synthetic>" }),
      assistant("a2", [{ type: "text", text: "No response requested." }], { model: "claude" }),
      user("u1", "[Request interrupted by user]"),
      user("u2", "[Request interrupted by user for tool use]"),
      user("u3", ""),
      user("u4", "<command-name>/x</command-name>"),
      user("u5", "<task-notification><task-id>abc</task-id></task-notification>"),
      assistant("a3", [text("reply")]),
      assistant("a4", []),
      assistant("a5", "plain string content"),
    ],
  },
  {
    name: "compaction",
    messages: [
      user("u1", "first"),
      assistant("a1", [text("one")]),
      user("u2", COMPACT),
      assistant("a2", [text("skipped summary reply")]),
      user("u3", "after compaction"),
      assistant("a3", [text("kept")]),
    ],
  },
  {
    name: "turn context blocks and emoji",
    messages: [
      user("u1", [text("<codebot_saved_memories>\nm"), text("real question 😀")]),
      user("u2", [text("<codebot_turn_style>x")]),
      assistant("a1", [text("pre 😀"), { type: "thinking", thinking: "think" }, text("post 😀")]),
      assistant("a2", [{ type: "thinking", thinking: "" }, toolUse("", "x"), toolUse("t", "")]),
    ],
  },
];

const PREDICATE_TEXTS = [
  "",
  "  <command-name>x",
  "<local-command-stdout>a",
  "<local-command-stderr>",
  "<task-notification>",
  "<codebot_lost_background_work>",
  "[Request interrupted by user]",
  " [Request interrupted by user for tool use] ",
  "[Request interrupted by user]x",
  "[Request interrupted by user [a]]",
  COMPACT,
  "This session is being continued",
];

async function recordAll() {
  const fragments = [];
  for (const testCase of CASES) {
    const per = [];
    for (const items of ["full", "none"] as const) {
      const out: unknown[] = [];
      await Effect.runPromise(
        claudeHistoryFromMessages(async () => testCase.messages as never)({ threadId: "t", items }, (fragment) =>
          Effect.sync(() => {
            out.push(fragment);
            return true;
          }),
        ),
      );
      per.push({ items, output: out });
    }
    fragments.push({ name: testCase.name, messages: testCase.messages, results: per });
  }
  return {
    fragments,
    predicates: PREDICATE_TEXTS.map((t) => ({
      text: t,
      interrupt: isClaudeInterruptMarker(t),
      compaction: isClaudeCompactionSummary(t),
      local: isClaudeLocalCommand(t),
      task: isClaudeTaskNotification(t),
    })),
    placeholders: [
      { model: "<synthetic>", content: [text("No response requested.")] },
      { model: "<synthetic>", content: [text("No response requested."), text("x")] },
      { model: "x", content: [text("No response requested.")] },
      { model: "<synthetic>", content: "No response requested." },
    ].map((message) => ({ message, output: isClaudeNoResponsePlaceholder(message) })),
    turnIds: [
      ["s", "task", "run"],
      ["session-2", "bg1", "r9"],
      ["", "", ""],
    ].map(([s, t, r]) => ({ args: [s, t, r], output: claudeTaskTurnId(s ?? "", t ?? "", r ?? "") })),
  };
}

describe("claude history goldens", () => {
  it("matches (or records) crates/claude/tests/fixtures/history.json", async () => {
    const recorded = JSON.parse(JSON.stringify(await recordAll()));
    if (process.env.RECORD_CLAUDE_HISTORY === "1") {
      mkdirSync(dirname(FIXTURE), { recursive: true });
      writeFileSync(FIXTURE, `${JSON.stringify(recorded, null, 1)}\n`);
      return;
    }
    expect(recorded).toEqual(JSON.parse(readFileSync(FIXTURE, "utf8")));
  });
});
