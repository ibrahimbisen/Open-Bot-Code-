// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: fixtures are plain JSON recorded from the TS code.
// Records (RECORD_CLAUDE_SLASH=1) or verifies the golden fixture crates/claude/tests/fixtures/slash.json, which the Rust
// `slash` module is tested against (cargo test -p codebot-claude --test slash). Without RECORD the test fails when the TS
// code no longer produces the stored output, so the Rust port cannot drift silently.
import { mkdirSync, mkdtempSync, readFileSync, rmSync, utimesSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { Effect } from "effect";
import { describe, expect, it, vi } from "vitest";
import { claudeContextCategories } from "../../backend/claude-context-categories";
import { sanitizeProjectPath } from "../../backend/claude-history";
import { readClaudeCustomCommands } from "../../backend/slash-commands/claude-custom-commands";
import {
  claudeSessionReport,
  foldClaudeCommandList,
  foldClaudeInitialization,
  foldClaudeInitMessage,
  newClaudeSessionCommands,
} from "../../backend/slash-commands/claude-session-commands";
import { listClaudeSessions } from "../../backend/slash-commands/claude-sessions";
import { decodeClaudeSlashCommands } from "../../backend/slash-commands/slash-command-rows";

const FIXTURE = join(__dirname, "../../../crates/claude/tests/fixtures/slash.json");
vi.setConfig({ testTimeout: 60_000 });

const long = (n: number, c = "x") => c.repeat(n);
const ROW_INPUTS: unknown[] = [
  [],
  "not a list",
  [
    {
      name: "/compact",
      description: "  Summarize  ",
      argumentHint: " <focus> ",
      aliases: ["/c", "c", "compact", "cc"],
      builtin: true,
    },
  ],
  [
    { name: "dup", description: "a" },
    { name: "dup", description: "b", builtin: true },
    { name: "dup", description: "c", builtin: true },
  ],
  [
    { name: "" },
    { name: "   " },
    { name: "///" },
    { name: "a\u0007b" },
    { name: "a b" },
    { name: long(201) },
    { name: long(200) },
    5,
    null,
    "x",
  ],
  [
    {
      name: "long",
      description: long(2500),
      argumentHint: long(450),
      aliases: Array.from({ length: 30 }, (_, i) => `a${i}`),
    },
  ],
  [{ name: "emoji", description: `${long(1997)}😀😀 tail` }],
  [
    { name: "ws", description: " ﻿ x  " },
    { name: "z", aliases: "no" },
  ],
  Array.from({ length: 2100 }, (_, i) => ({ name: `cmd${i}` })),
];

function recordRows() {
  return ROW_INPUTS.map((input) => ({ input, output: decodeClaudeSlashCommands(input) }));
}

const HOST = [
  { project: true, user: false },
  { project: false, user: true },
];
const FOLD_SCENARIOS: { steps: { op: string; value?: unknown; thread?: string; host?: number }[] }[] = [
  {
    steps: [
      { op: "report", thread: "t1", host: 0 },
      {
        op: "init",
        value: {
          commands: [{ name: "compact", builtin: true }, { name: "review", aliases: ["rv"] }, { name: "x" }],
          claude_code_version: " 2.1.5 ",
        },
      },
      { op: "report", thread: "t1", host: 0 },
      { op: "report", thread: "t1", host: 0 },
      { op: "report", thread: "t1", host: 1 },
      {
        op: "message",
        value: {
          claude_code_version: long(81),
          slash_commands: ["compact", "/rv", "extra", "extra"],
          terminal_slash_commands: ["compact"],
          skills: ["review", "other"],
          plugins: [{ name: "p1" }, { name: long(201) }, { nome: "x" }, 3],
        },
      },
      { op: "report", thread: "t1", host: 0 },
      { op: "list", value: [{ name: "compact" }, { name: "extra" }] },
      { op: "report", thread: "t1", host: 0 },
      { op: "message", value: "bad" },
      { op: "init", value: { commands: 4 } },
      { op: "report", thread: "t2", host: 0 },
    ],
  },
  {
    steps: [
      { op: "message", value: { slash_commands: ["a", "b"] } },
      { op: "report", thread: "only-names", host: 0 },
      { op: "message", value: { slash_commands: ["a"], skills: [] } },
      { op: "report", thread: "only-names", host: 1 },
      { op: "list", value: "nope" },
      { op: "init", value: null },
    ],
  },
];

function recordFold() {
  return FOLD_SCENARIOS.map((scenario) => {
    const state = newClaudeSessionCommands();
    const outputs = scenario.steps.map((step) => {
      if (step.op === "init") foldClaudeInitialization(state, step.value);
      else if (step.op === "list") foldClaudeCommandList(state, step.value);
      else if (step.op === "message") return foldClaudeInitMessage(state, step.value);
      else return claudeSessionReport(state, step.thread ?? "", HOST[step.host ?? 0] as never);
      return null;
    });
    return { ...scenario, outputs };
  });
}

const md = (front: string, body = "Body line\n") => `---\n${front}\n---\n${body}`;
const CUSTOM_CASES: { files: Record<string, string> }[] = [
  {
    files: {
      "commands/plain.md": "# Heading text\nmore",
      "commands/with-front.md": md('description: "  Quoted   desc "\nargument-hint: <file>'),
      "commands/crlf.md": "---\r\ndescription: crlf desc\r\nargument-hint: '[a b]'\r\n---\r\nbody\r\n",
      "commands/bom.md": `﻿${md("description: with bom")}`,
      "commands/folded.md": md("description: >\n  folded text\n  second\nargument-hint: x"),
      "commands/literal-dash.md": md("description: |-\n  lit"),
      "commands/number.md": md("description: 42\nargument-hint: 7"),
      "commands/broken.md": md("description: [unclosed\nargument-hint: still-raw"),
      "commands/nofront.md": "\n\n## Title only\n",
      "commands/empty.md": "",
      "commands/unterminated.md": "---\ndescription: nope\nbody",
      "commands/endfront.md": "---\ndescription: at end\n---",
      "commands/.hidden.md": "hidden",
      "commands/notes.txt": "skip",
      "commands/UPPER.MD": "# Upper ext",
      "commands/b.md": "# b",
      "commands/C.md": "# C big",
      "commands/a.md": "# a",
      "commands/a-b.md": "# a-b",
      "commands/a_b.md": "# a_b",
      "commands/a1.md": "# a1",
      "commands/ns/deep.md": "# deep",
      "commands/ns/more/deeper.md": md("description: deeper one"),
      "commands/日本語.md": "# nihongo",
      "skills/alpha/SKILL.md": md("name: alpha-skill\ndescription: Alpha skill\nargument-hint: <x>"),
      "skills/beta/SKILL.md": md("description: Beta"),
      "skills/hidden/SKILL.md": md("user-invocable: false\ndescription: nope"),
      "skills/hidden2/SKILL.md": md("user-invocable: 'false'\ndescription: raw"),
      "skills/same/SKILL.md": md("name: same\n"),
      "skills/noskill/README.md": "x",
      "skills/file-not-dir": "x",
    },
  },
  {
    files: Object.fromEntries(
      Array.from({ length: 520 }, (_, i) => [`commands/c${String(i).padStart(4, "0")}.md`, `# c${i}`]),
    ),
  },
  {
    files: {
      "commands/~tilde.md": "# ~tilde",
      "commands/$dollar.md": "# $dollar",
      "commands/é-accent.md": "# é-accent",
      "commands/e-plain.md": "# e-plain",
      "commands/f.md": "# f",
      "commands/ space.md": "#  space",
      "commands/10.md": "# 10",
      "commands/9.md": "# 9",
      "commands/_under.md": "# _under",
      "commands/-dash.md": "# -dash",
      "commands/Zed.md": "# Zed",
      "commands/zed2.md": "# zed2",
      "commands/Ωmega.md": "# Ωmega",
      "commands/ä.md": "# ä",
      "commands/b.md": "# b",
      "skills/Émile/SKILL.md": "# skill",
      "skills/zeta/SKILL.md": "# skill",
      "skills/_x/SKILL.md": "# skill",
      "skills/Alpha/SKILL.md": "# skill",
    },
  },
  { files: { "commands/a/b/c/d/e/f/g/h/deep.md": "# too deep", "commands/a/b/c/d/e/f/ok.md": "# ok depth" } },
  { files: {} },
];

async function recordCustom() {
  const out = [];
  for (const [index, testCase] of CUSTOM_CASES.entries()) {
    const root = mkdtempSync(join(tmpdir(), `claude-custom-${index}-`));
    try {
      for (const [path, content] of Object.entries(testCase.files)) {
        mkdirSync(dirname(join(root, path)), { recursive: true });
        writeFileSync(join(root, path), content);
      }
      const project = await Effect.runPromise(readClaudeCustomCommands(root, "project"));
      const user = await Effect.runPromise(readClaudeCustomCommands(root, "user"));
      out.push({ files: testCase.files, project, user });
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  }
  return out;
}

const CONTEXT_INPUTS: unknown[] = [
  null,
  {},
  { totalTokens: 100, categories: [] },
  {
    totalTokens: 1000,
    categories: [
      { name: "System prompt", tokens: 100 },
      { name: "System tools", tokens: 200 },
      { name: "MCP tools", tokens: 50 },
      { name: "Skills", tokens: 10 },
      { name: "Custom agents", tokens: 5 },
      { name: "Memory files", tokens: 20 },
      { name: "Messages", tokens: 400 },
      { name: "Free space", tokens: 215 },
      { name: "MCP tools", tokens: 999, isDeferred: true },
    ],
    messageBreakdown: { toolCallTokens: 30, toolResultTokens: 70 },
  },
  {
    totalTokens: 300,
    categories: [
      { name: "System prompt", tokens: 100 },
      { name: "Messages", tokens: 300 },
    ],
  },
  { totalTokens: 50, categories: [{ name: "System prompt", tokens: 100 }] },
  {
    totalTokens: 10,
    categories: [{ name: "Messages", tokens: 20 }],
    messageBreakdown: { toolCallTokens: 5, toolResultTokens: 0 },
  },
  {
    totalTokens: 400,
    categories: [{ name: "Messages", tokens: 100 }],
    messageBreakdown: { toolCallTokens: 500, toolResultTokens: 0 },
  },
  { totalTokens: 400, categories: [{ name: "Messages", tokens: 100 }], messageBreakdown: { toolCallTokens: 5 } },
  { totalTokens: -1, categories: [] },
  { totalTokens: 10, categories: [{ name: "Messages", tokens: -3 }] },
  { totalTokens: 10, categories: [{ name: "Messages", tokens: 3, isDeferred: "yes" }] },
  { totalTokens: 10, categories: [{ name: "Messages", tokens: 2.5 }] },
  {
    totalTokens: 10,
    categories: [
      { name: "Messages", tokens: 4 },
      { name: "Messages", tokens: 4 },
      { name: "Skills", tokens: 1 },
    ],
  },
  {
    totalTokens: 0,
    categories: [
      { name: "Messages", tokens: 0 },
      { name: "System prompt", tokens: 1 },
    ],
  },
  { totalTokens: 100, categories: [{ name: "Skills", tokens: 10 }], extra: true },
];

function recordContext() {
  return CONTEXT_INPUTS.map((input) => ({ input, output: claudeContextCategories(input) ?? null }));
}

const UUID = (n: number) => `${String(n).padStart(8, "0")}-1111-2222-3333-444444444444`;
const line = (value: unknown) => JSON.stringify(value);
const user = (text: unknown, extra: object = {}) =>
  line({ type: "user", message: { role: "user", content: text }, ...extra });
interface SessionFile {
  name: string;
  content: string;
  mtimeMs: number;
}
const SESSION_FILES: SessionFile[] = [
  {
    name: `${UUID(1)}.jsonl`,
    mtimeMs: 1_700_000_001_000,
    content: [
      user("Hello   world\nsecond", { timestamp: "2026-01-02T03:04:05.678Z", gitBranch: "main" }),
      user("later", { gitBranch: " dev " }),
    ].join("\n"),
  },
  {
    name: `${UUID(2)}.jsonl`,
    mtimeMs: 1_700_000_002_000,
    content: [line({ type: "custom-title", customTitle: "  My   title " }), user("p")].join("\n"),
  },
  {
    name: `${UUID(3)}.jsonl`,
    mtimeMs: 1_700_000_003_000,
    content: [
      user("<command-name>/x</command-name>"),
      user([{ type: "image" }, { type: "text", text: "from array" }]),
      line({ type: "ai-title", aiTitle: "AI T" }),
    ].join("\n"),
  },
  { name: `${UUID(4)}.jsonl`, mtimeMs: 1_700_000_004_000, content: [user("side", { isSidechain: true })].join("\n") },
  {
    name: `${UUID(5)}.jsonl`,
    mtimeMs: 1_700_000_005_000,
    content: [user("meta", { isMeta: true }), line({ type: "summary", summary: "Sum" })].join("\n"),
  },
  { name: `${UUID(6)}.jsonl`, mtimeMs: 1_700_000_006_000, content: [user("meta", { isMeta: true })].join("\n") },
  { name: "not-a-uuid.jsonl", mtimeMs: 1_700_000_007_000, content: user("x") },
  {
    name: `${UUID(8)}.jsonl`.toUpperCase(),
    mtimeMs: 1_700_000_008_000,
    content: "garbage\n{bad json\n" + user("upper"),
  },
  {
    name: `${UUID(9)}.jsonl`,
    mtimeMs: 1_700_000_009_000,
    content: [
      user(long(500, "é")),
      line({ type: "summary", summary: null, aiTitle: "fallback" }),
      line({ type: "custom-title", customTitle: "" }),
    ].join("\n"),
  },
  {
    name: `${UUID(10)}.jsonl`,
    mtimeMs: 1_700_000_010_000,
    content: [
      user("first in head"),
      ...Array.from({ length: 4000 }, (_, i) => line({ type: "assistant", n: i, pad: long(40) })),
      line({ type: "custom-title", customTitle: "tail title" }),
      line({ type: "x", gitBranch: "tail-branch" }),
    ].join("\n"),
  },
  {
    name: `${UUID(11)}.jsonl`,
    mtimeMs: 1_700_000_011_000,
    content: [
      user("a"),
      ...Array.from({ length: 3000 }, () => line({ type: "assistant", pad: long(60) })),
      line({ type: "x", isSidechain: true }),
    ].join("\n"),
  },
];

async function recordSessions() {
  const config = mkdtempSync(join(tmpdir(), "claude-sessions-"));
  try {
    const cwd = "/work/some project";
    const folder = join(config, "projects", sanitizeProjectPath(cwd));
    mkdirSync(folder, { recursive: true });
    for (const file of SESSION_FILES) {
      writeFileSync(join(folder, file.name), file.content);
      utimesSync(join(folder, file.name), file.mtimeMs / 1000, file.mtimeMs / 1000);
    }
    const runs = [];
    for (const limit of [50, 3]) {
      const output = await Effect.runPromise(listClaudeSessions({ cwd, configDirectory: config, limit }));
      runs.push({ cwd, limit, output });
    }
    const empty = await Effect.runPromise(listClaudeSessions({ cwd: "/nowhere", configDirectory: config, limit: 5 }));
    runs.push({ cwd: "/nowhere", limit: 5, output: empty });
    return { files: SESSION_FILES, runs };
  } finally {
    rmSync(config, { recursive: true, force: true });
  }
}

async function recordAll() {
  return {
    rows: recordRows(),
    fold: recordFold(),
    custom: await recordCustom(),
    context: recordContext(),
    sessions: await recordSessions(),
  };
}

describe("claude slash-command / session / context goldens", () => {
  it("matches (or records) crates/claude/tests/fixtures/slash.json", async () => {
    const recorded = JSON.parse(JSON.stringify(await recordAll()));
    if (process.env.RECORD_CLAUDE_SLASH === "1") {
      mkdirSync(dirname(FIXTURE), { recursive: true });
      writeFileSync(FIXTURE, `${JSON.stringify(recorded, null, 1)}\n`);
      return;
    }
    expect(recorded).toEqual(JSON.parse(readFileSync(FIXTURE, "utf8")));
  });
});
