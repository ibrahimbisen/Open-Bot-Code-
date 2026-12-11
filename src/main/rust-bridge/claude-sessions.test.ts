// biome-ignore-all lint/plugin: test doubles carry generic JSON payloads.
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  realpathSync,
  rmSync,
  symlinkSync,
  utimesSync,
  writeFileSync,
} from "node:fs";
import { homedir, tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { listSessions } from "@anthropic-ai/claude-agent-sdk";
import { Effect } from "effect";
import { afterAll, beforeAll, describe, expect, it, vi } from "vitest";
import { ClaudeAgentClient } from "../../backend/claude-client";
import type { ClaudeCliInfo } from "../../backend/cli";
import { claudeCustomListing } from "../../backend/slash-commands/claude-command-probe";
import { CLAUDE_SESSIONS_LIST_METHOD, listClaudeSessions } from "../../backend/slash-commands/claude-sessions";
import { SLASH_COMMANDS_CUSTOM_METHOD } from "../../backend/slash-commands/slash-command-rows";
import {
  type ClaudeHostBridge,
  claudeHostListings,
  createRustClaudeQueryFactory,
  resolveClaudeHostBinary,
  withClaudeHostListings,
} from "./claude";
import { RustBridgeClient } from "./client";

type QueryFactory = NonNullable<ConstructorParameters<typeof ClaudeAgentClient>[1]>;

const FIXTURE = join(__dirname, "../../../crates/claude/tests/fixtures/sdk-sessions.json");
vi.setConfig({ testTimeout: 60_000 });

type Entry =
  | { kind: "file"; path: string; content: string; mtimeMs: number }
  | { kind: "dir"; path: string }
  | { kind: "link"; path: string; target: string };

interface Run {
  readonly cwd: string;
  readonly limit: number;
  readonly folderName?: string;
}

function folderName(path: string): string {
  const name = path.replace(/[^a-zA-Z0-9]/g, "-");
  if (name.length <= 200) return name;
  let hash = 0;
  for (let index = 0; index < path.length; index++) hash = ((hash << 5) - hash + path.charCodeAt(index)) | 0;
  return `${name.slice(0, 200)}-${Math.abs(hash).toString(36)}`;
}

const id = (n: number) => `${String(n).padStart(8, "0")}-aaaa-4bbb-8ccc-${String(n).padStart(12, "0")}`;
const line = (value: unknown) => JSON.stringify(value);
const user = (content: unknown, extra: object = {}) =>
  line({ type: "user", message: { role: "user", content }, ...extra });
const answer = (extra: object = {}) =>
  line({
    type: "assistant",
    message: { role: "assistant", stop_reason: "end_turn", content: [{ type: "text", text: "ok" }] },
    ...extra,
  });
const padding = (count: number) =>
  Array.from({ length: count }, (_, n) => line({ type: "progress", n, pad: "p".repeat(60) }));
const LONG = `long/${"segment-".repeat(30)}end`;
const A = "{folder:work/my-app}";
const B = "{folder:long}";

const ENTRIES: Entry[] = [
  { kind: "dir", path: "{root}/work/my-app" },
  { kind: "dir", path: "{root}/work/my_app" },
  { kind: "dir", path: "{root}/work/override" },
  { kind: "dir", path: `{root}/${LONG}` },
  {
    kind: "file",
    path: `${A}/${id(1)}.jsonl`,
    mtimeMs: 1_767_000_001_000.25,
    content: [
      user("Fix the build", {
        timestamp: "2026-01-02T03:04:05.678Z",
        cwd: "{real}/work/my-app",
        gitBranch: "main",
        parentUuid: null,
      }),
      answer({ parentUuid: "x" }),
    ].join("\n"),
  },
  {
    kind: "file",
    path: `${A}/${id(2)}.jsonl`,
    mtimeMs: 1_767_000_002_000,
    content: [
      line({ type: "ai-title", aiTitle: "Head AI title" }),
      user("prompt two", { gitBranch: "head-branch", cwd: "{real}/work/my-app" }),
      "{pad:1200}",
      '{"type":"custom-title","customTitle":"first"}',
      '{"type":"custom-title","customTitle": "second \\"quoted\\" \\u00e9 end"}',
      line({ type: "x", gitBranch: "feature/x" }),
    ].join("\n"),
  },
  {
    kind: "file",
    path: `${A}/${id(3)}.jsonl`,
    mtimeMs: 1_767_000_003_000,
    content: user("hello sidecar", { cwd: "{real}/work/my-app" }),
  },
  {
    kind: "file",
    path: `${A}/${id(3)}/custom-title.json`,
    mtimeMs: 1_767_000_003_000,
    content: line({ customTitle: `  Side\u0007car \u200b title ${"é".repeat(250)}  ` }),
  },
  {
    kind: "file",
    path: `${A}/${id(4)}.jsonl`,
    mtimeMs: 1_767_000_004_000,
    content: [
      line({ type: "system", text: "no prompt" }),
      line({ type: "x", lastPrompt: "the last prompt", summary: "a summary" }),
    ].join("\n"),
  },
  {
    kind: "file",
    path: `${A}/${id(5)}.jsonl`,
    mtimeMs: 1_767_000_005_000,
    content: line({ type: "summary", summary: "Only a summary" }),
  },
  {
    kind: "file",
    path: `${A}/${id(6)}.jsonl`,
    mtimeMs: 1_767_000_006_000,
    content: [user("side", { isSidechain: true }), user("later")].join("\n"),
  },
  {
    kind: "file",
    path: `${A}/${id(7)}.jsonl`,
    mtimeMs: 1_767_000_007_000,
    content: [
      user("meta text", { isMeta: true }),
      user([{ type: "tool_result", content: "r" }]),
      user("<command-name>/review</command-name>\n<command-args></command-args>"),
      user("<local-command-stdout>out</local-command-stdout>"),
      user("[Request interrupted by user for tool use]"),
    ].join("\n"),
  },
  {
    kind: "file",
    path: `${A}/${id(8)}.jsonl`,
    mtimeMs: 1_767_000_008_000,
    content: user("<bash-input>  ls -la\n</bash-input>"),
  },
  {
    kind: "file",
    path: `${A}/${id(9)}.jsonl`,
    mtimeMs: 1_767_000_009_000,
    content: user(`${"w".repeat(199)}😀 and more text after the cut ${"z".repeat(60)}`),
  },
  {
    kind: "file",
    path: `${A}/${id(10)}.jsonl`,
    mtimeMs: 1_767_000_010_000,
    content: user([
      { type: "image", source: {} },
      {
        type: "text",
        text: 'Look:\n\n<pasted_content id="ab12">\nPASTED BODY\n</pasted_content id="ab12">\n\nmore words',
      },
    ]),
  },
  {
    kind: "file",
    path: `${A}/${id(11)}.jsonl`,
    mtimeMs: 1_767_000_011_000,
    content: user([{ type: "image", source: {} }]),
  },
  {
    kind: "file",
    path: `${A}/${id(12)}.jsonl`,
    mtimeMs: 1_767_000_012_000,
    content: user([{ type: "document", source: {} }]),
  },
  {
    kind: "file",
    path: `${A}/${id(13)}.jsonl`,
    mtimeMs: 1_767_000_013_000,
    content: [user("summary of before", { isCompactSummary: true }), user("  after   compaction  ")].join("\n"),
  },
  { kind: "file", path: `${A}/${id(14)}.jsonl`, mtimeMs: 1_767_000_014_000, content: "" },
  { kind: "file", path: `${A}/${id(15)}.jsonl`, mtimeMs: 1_767_000_015_000, content: "garbage\n{bad json" },
  {
    kind: "file",
    path: `${A}/${id(16)}.jsonl`,
    mtimeMs: 1_767_000_016_000,
    content: [user("went on elsewhere"), answer(), line({ type: "continued-in", continuedInSessionId: id(17) })].join(
      "\n",
    ),
  },
  {
    kind: "file",
    path: `${A}/${id(17)}.jsonl`,
    mtimeMs: 1_767_000_017_000,
    content: user("continued here", { parentUuid: "p" }),
  },
  {
    kind: "file",
    path: `${A}/${id(18)}.jsonl`,
    mtimeMs: 1_767_000_018_000,
    content: [user("target missing"), line({ type: "continued-in", continuedInSessionId: id(99) })].join("\n"),
  },
  {
    kind: "file",
    path: `${A}/${id(19)}.jsonl`,
    mtimeMs: 1_767_000_019_000,
    content: [
      user("came back"),
      line({ type: "continued-in", continuedInSessionId: id(17) }),
      user("a later prompt"),
    ].join("\n"),
  },
  {
    kind: "file",
    path: `${A}/${id(20)}.jsonl`,
    mtimeMs: 1_767_000_020_000,
    content: [user("big target"), line({ type: "continued-in", continuedInSessionId: id(21) })].join("\n"),
  },
  {
    kind: "file",
    path: `${A}/${id(21)}.jsonl`,
    mtimeMs: 1_767_000_021_000,
    content: [user("big file head"), "{pad:1500}", line({ type: "x", parentUuid: "middle" }), "{pad:1500}"].join("\n"),
  },
  {
    kind: "file",
    path: `${A}/${id(22)}.jsonl`,
    mtimeMs: 1_767_000_022_000,
    content: [user("small target"), line({ type: "continued-in", continuedInSessionId: id(23) })].join("\n"),
  },
  { kind: "file", path: `${A}/${id(23)}.jsonl`, mtimeMs: 1_767_000_023_000, content: user("no parent mark") },
  {
    kind: "file",
    path: `${A}/${id(24)}.jsonl`,
    mtimeMs: 1_767_000_024_000,
    content: [
      user("moved", { cwd: "{real}/work/my-app" }),
      line({ type: "relocated", relocatedCwd: "{real}/work/relocated-here" }),
    ].join("\n"),
  },
  {
    kind: "file",
    path: `${A}/${id(25)}.jsonl`,
    mtimeMs: 1_767_000_025_000,
    content: user("other folder", { cwd: "{real}/work/my_app" }),
  },
  {
    kind: "file",
    path: `${A}/${id(26)}.jsonl`,
    mtimeMs: 1_767_000_026_000,
    content: user("gone folder", { cwd: "{real}/work/my app" }),
  },
  {
    kind: "file",
    path: `${A}/${id(27)}.jsonl`,
    mtimeMs: 1_767_000_027_000,
    content: user("case", { cwd: "{real}/work/MY-APP" }),
  },
  {
    kind: "file",
    path: `${A}/${id(28)}.jsonl`,
    mtimeMs: 1_767_000_028_000,
    content: [user("tagged"), line({ type: "tag", tag: "first" }), line({ type: "tag", tag: "last" })].join("\n"),
  },
  {
    kind: "file",
    path: `${A}/${id(29)}.jsonl`,
    mtimeMs: 1_767_000_029_000,
    content: [user("empty tag"), line({ type: "tag", tag: "" })].join("\n"),
  },
  { kind: "file", path: `${A}/${id(30).toUpperCase()}.jsonl`, mtimeMs: 1_767_000_030_000, content: user("upper id") },
  { kind: "file", path: `${A}/not-a-uuid.jsonl`, mtimeMs: 1_767_000_031_000, content: user("skipped") },
  { kind: "file", path: `${A}/${id(31)}.JSONL`, mtimeMs: 1_767_000_031_000, content: user("upper extension") },
  { kind: "link", path: `${A}/${id(32)}.jsonl`, target: `${id(1)}.jsonl` },
  { kind: "dir", path: `${A}/${id(33)}.jsonl` },
  {
    kind: "file",
    path: `${A}/${id(34)}.jsonl`,
    mtimeMs: 1_767_000_034_000,
    content: user("offset time", { timestamp: "2026-01-02T03:04:05.678+02:00" }),
  },
  {
    kind: "file",
    path: `${A}/${id(35)}.jsonl`,
    mtimeMs: 1_767_000_035_000,
    content: user("bad time", { timestamp: "soon" }),
  },
  { kind: "file", path: `${A}/${id(36)}.jsonl`, mtimeMs: 1_767_000_036_000, content: user("tie one") },
  { kind: "file", path: `${A}/${id(37)}.jsonl`, mtimeMs: 1_767_000_036_000, content: user("tie two") },
  {
    kind: "file",
    path: `${A}/${id(38)}.jsonl`,
    mtimeMs: 1_767_000_038_000,
    content: [user("escapes"), '{"type":"custom-title","customTitle":"bad \\x escape"}'].join("\n"),
  },
  {
    kind: "file",
    path: `${B}/${id(40)}.jsonl`,
    mtimeMs: 1_767_000_040_000,
    content: user("long path session", { cwd: `{real}/${LONG}` }),
  },
  {
    kind: "file",
    path: `{prefix:long}-otherhash/${id(41)}.jsonl`,
    mtimeMs: 1_767_000_041_000,
    content: user("found by its cwd", { cwd: `{real}/${LONG}` }),
  },
  {
    kind: "file",
    path: `{prefix:long}-wrongcwd/${id(42)}.jsonl`,
    mtimeMs: 1_767_000_042_000,
    content: user("another project", { cwd: "{real}/elsewhere" }),
  },
  {
    kind: "file",
    path: `{prefix:long}-otherhash/${id(40)}.jsonl`,
    mtimeMs: 1_767_000_043_000,
    content: user("same id, newer", { cwd: `{real}/${LONG}` }),
  },
  {
    kind: "file",
    path: `{config}/projects/custom-name/${id(50)}.jsonl`,
    mtimeMs: 1_767_000_050_000,
    content: user("by the name variable"),
  },
  {
    kind: "file",
    path: `{folder:work/override}/${id(51)}.jsonl`,
    mtimeMs: 1_767_000_051_000,
    content: user("by the hashed name"),
  },
];

const RUNS: Run[] = [
  { cwd: "{root}/work/my-app", limit: 50 },
  { cwd: "{root}/work/my-app", limit: 3 },
  { cwd: "{root}/work/my-app", limit: 0 },
  { cwd: `{root}/${LONG}`, limit: 50 },
  { cwd: "{root}/work/override", limit: 50, folderName: "custom-name" },
  { cwd: "{root}/missing", limit: 5 },
];

const NAMES = [
  "/Users/someone/work/my-app",
  `/Users/someone/${"x".repeat(300)}`,
  `/tmp/é😀 ${"deep/".repeat(60)}`,
  "C:\\Users\\someone\\project",
];

const REAL_LENGTH = 150;

interface Place {
  readonly base: string;
  readonly root: string;
  readonly real: string;
}

function expand(text: string, place: Place): string {
  const config = join(place.root, "config");
  return text
    .replace(/\{folder:([^}]*)\}/g, (_, rel: string) =>
      join(config, "projects", folderName(rel === "long" ? `${place.real}/${LONG}` : `${place.real}/${rel}`)),
    )
    .replace(/\{prefix:([^}]*)\}/g, (_, rel: string) =>
      join(
        config,
        "projects",
        `${place.real}/${rel === "long" ? LONG : rel}`.replace(/[^a-zA-Z0-9]/g, "-").slice(0, 200),
      ),
    )
    .replaceAll("{config}", config)
    .replaceAll("{real}", place.real)
    .replaceAll("{root}", place.root);
}

function build(place: Place): void {
  for (const entry of ENTRIES) {
    const path = expand(entry.path, place);
    if (entry.kind === "dir") {
      mkdirSync(path, { recursive: true });
      continue;
    }
    mkdirSync(dirname(path), { recursive: true });
    if (entry.kind === "link") {
      symlinkSync(entry.target, path);
      continue;
    }
    writeFileSync(
      path,
      expand(entry.content, place).replace(/\{pad:(\d+)\}/g, (_, count: string) => padding(Number(count)).join("\n")),
    );
    utimesSync(path, entry.mtimeMs / 1000, entry.mtimeMs / 1000);
  }
}

function placeholders(value: unknown, place: Place): unknown {
  return JSON.parse(JSON.stringify(value).replaceAll(place.real, "{real}").replaceAll(place.root, "{root}"));
}

async function withSdkEnv<T>(configDir: string, folder: string | undefined, work: () => Promise<T>): Promise<T> {
  const saved = { config: process.env.CLAUDE_CONFIG_DIR, name: process.env.CLAUDE_CODE_PROJECT_DIR_NAME };
  process.env.CLAUDE_CONFIG_DIR = configDir;
  if (folder === undefined) delete process.env.CLAUDE_CODE_PROJECT_DIR_NAME;
  else process.env.CLAUDE_CODE_PROJECT_DIR_NAME = folder;
  try {
    return await work();
  } finally {
    if (saved.config === undefined) delete process.env.CLAUDE_CONFIG_DIR;
    else process.env.CLAUDE_CONFIG_DIR = saved.config;
    if (saved.name === undefined) delete process.env.CLAUDE_CODE_PROJECT_DIR_NAME;
    else process.env.CLAUDE_CODE_PROJECT_DIR_NAME = saved.name;
  }
}

async function record(place: Place) {
  const runs = [];
  const found: string[][] = [];
  for (const run of RUNS) {
    const cwd = expand(run.cwd, place);
    const configDirectory = join(place.root, "config");
    const { sdk, app } = await withSdkEnv(configDirectory, run.folderName, async () => ({
      sdk: await listSessions({ dir: cwd, limit: run.limit, includeWorktrees: false }),
      app: await Effect.runPromise(listClaudeSessions({ cwd, configDirectory, limit: run.limit })),
    }));
    found.push(sdk.map((row) => row.sessionId).sort());
    runs.push({ ...run, sdk: placeholders(sdk, place), app: placeholders(app, place) });
  }
  const fixture = {
    realLength: REAL_LENGTH,
    entries: ENTRIES,
    long: LONG,
    runs,
    names: NAMES.map((path) => ({ path, folder: folderName(path) })),
  };
  return { fixture, found };
}

function scratch(): Place {
  const base = mkdtempSync(join(tmpdir(), "claude-sdk-sessions-"));
  const real = realpathSync(base);
  const pad = REAL_LENGTH - Buffer.byteLength(real) - 1;
  if (pad < 1) throw new Error(`the temporary folder path is too long for this test: ${real}`);
  const name = "p".repeat(pad);
  mkdirSync(join(base, name));
  return { base, root: join(base, name), real: join(real, name) };
}

describe.skipIf(process.platform === "win32")("Claude SDK session listing", () => {
  it("matches (or records) crates/claude/tests/fixtures/sdk-sessions.json", async () => {
    const place = scratch();
    try {
      build(place);
      const { fixture, found } = await record(place);
      expect(found[3]).toEqual([id(40), id(41)]);
      expect(found[4]).toEqual([id(50), id(51)]);
      const recorded = JSON.parse(JSON.stringify(fixture));
      if (process.env.RECORD_CLAUDE_SESSIONS === "1") {
        mkdirSync(dirname(FIXTURE), { recursive: true });
        writeFileSync(FIXTURE, `${JSON.stringify(recorded, null, 1)}\n`);
        return;
      }
      expect(recorded).toEqual(JSON.parse(readFileSync(FIXTURE, "utf8")));
    } finally {
      rmSync(place.base, { recursive: true, force: true });
    }
  });
});

const hostBinary = resolveClaudeHostBinary();

describe.skipIf(process.platform === "win32" || !existsSync(hostBinary))("claude-host slash listings", () => {
  let bridge: RustBridgeClient;
  let place: Place;
  beforeAll(async () => {
    place = scratch();
    build(place);
    bridge = new RustBridgeClient({ command: hostBinary, stopGraceMs: 500 });
    await bridge.start();
  });
  afterAll(async () => {
    await bridge.stop();
    rmSync(place.base, { recursive: true, force: true });
  });

  it("lists sessions like listClaudeSessions, through the SDK and the folder reader", async () => {
    const configDirectory = join(place.root, "config");
    const elsewhere = join(place.root, "elsewhere");
    const plainFolder = join(
      configDirectory,
      "projects",
      expand("{root}/work/my-app", place).replace(/[^a-zA-Z0-9]/g, "-"),
    );
    mkdirSync(plainFolder, { recursive: true });
    writeFileSync(
      join(plainFolder, `${id(60)}.jsonl`),
      user("folder reader row", { timestamp: "2026-01-02T03:04:05.678Z" }),
    );
    for (const run of RUNS) {
      const cwd = expand(run.cwd, place);
      const sdk = { configDir: configDirectory, home: homedir(), projectDirName: run.folderName ?? null };
      const params = { cwd, configDirectory, limit: run.limit };
      const fromSdk = await withSdkEnv(configDirectory, run.folderName, () =>
        Effect.runPromise(listClaudeSessions(params)),
      );
      expect(await bridge.request("claude:sessions.list", { ...params, sdk })).toEqual(fromSdk);
      const fromFolder = await withSdkEnv(elsewhere, run.folderName, () =>
        Effect.runPromise(listClaudeSessions(params)),
      );
      expect(
        await bridge.request("claude:sessions.list", { ...params, sdk: { ...sdk, configDir: elsewhere } }),
      ).toEqual(fromFolder);
    }
  });

  it("lists custom commands like claudeCustomListing", async () => {
    const project = join(place.root, "work", "my-app");
    const config = join(place.root, "config");
    const files: Record<string, string> = {
      [join(project, ".claude/commands/~tilde.md")]: "# tilde",
      [join(project, ".claude/commands/$dollar.md")]: "# dollar",
      [join(project, ".claude/commands/é-accent.md")]: "# accent",
      [join(project, ".claude/commands/e-plain.md")]: "# plain",
      [join(project, ".claude/commands/Zed.md")]: "# Zed",
      [join(project, ".claude/skills/beta/SKILL.md")]: "---\nname: beta\ndescription: Beta skill\n---\n",
      [join(config, "commands/user-one.md")]: "---\ndescription: User one\nargument-hint: <x>\n---\n",
    };
    for (const [path, content] of Object.entries(files)) {
      mkdirSync(dirname(path), { recursive: true });
      writeFileSync(path, content);
    }
    const locale = new Intl.Collator().resolvedOptions().locale;
    for (const flags of [
      { workspaceOnly: false, userSetup: true, plugins: false },
      { workspaceOnly: true, userSetup: false, plugins: false },
      { workspaceOnly: true, userSetup: false, plugins: true },
    ]) {
      const want = await Effect.runPromise(claudeCustomListing({ cwd: project, configDirectory: config, ...flags }));
      const got = await bridge.request("claude:customListing", {
        cwd: project,
        configDirectory: config,
        locale,
        ...flags,
      });
      expect(got).toEqual(JSON.parse(JSON.stringify(want)));
    }
  });

  it("answers ClaudeAgentClient's slash listings through the host when the Rust factory runs its queries", async () => {
    const configDirectory = join(place.root, "config");
    const asked: string[] = [];
    const counted: ClaudeHostBridge = {
      request: <Result>(method: string, params?: unknown) => {
        asked.push(method);
        return bridge.request<Result>(method, params);
      },
      onEvent: (listener) => bridge.onEvent(listener),
      start: () => bridge.start(),
    };
    const cli: ClaudeCliInfo = { executable: "/opt/claude/bin/claude", version: "2.1.336", source: "system" };
    const client = (createQuery: QueryFactory, userSetup: boolean) =>
      new ClaudeAgentClient(
        cli,
        createQuery,
        undefined,
        30_000,
        undefined,
        undefined,
        undefined,
        undefined,
        join(place.root, "state"),
        () => ({ CLAUDE_CONFIG_DIR: configDirectory }),
        undefined,
        undefined,
        () => userSetup,
      );
    const noQueries = (): QueryFactory => () => {
      throw new Error("The listings start no query.");
    };
    expect(claudeHostListings(createRustClaudeQueryFactory(counted))).toBeDefined();
    const clients = [true, false].map((userSetup) => ({
      host: client(withClaudeHostListings(noQueries(), counted), userSetup),
      sdk: client(noQueries(), userSetup),
    }));
    const ask = (target: ClaudeAgentClient, method: string, params: unknown) =>
      Effect.runPromise(target.request(method, params, (value: unknown) => value));
    for (const pair of clients) {
      pair.host.start();
      pair.sdk.start();
    }
    try {
      const cwd = expand("{root}/work/my-app", place);
      await withSdkEnv(configDirectory, undefined, async () => {
        for (const { host, sdk } of clients) {
          for (const params of [{ cwd }, { cwd, workspaceOnly: true }]) {
            const want = JSON.parse(JSON.stringify(await ask(sdk, SLASH_COMMANDS_CUSTOM_METHOD, params)));
            expect(await ask(host, SLASH_COMMANDS_CUSTOM_METHOD, params)).toEqual(want);
          }
          for (const params of [{ cwd }, { cwd, limit: 3 }, { cwd, limit: 0 }]) {
            expect(await ask(host, CLAUDE_SESSIONS_LIST_METHOD, params)).toEqual(
              await ask(sdk, CLAUDE_SESSIONS_LIST_METHOD, params),
            );
          }
        }
      });
      expect(asked.filter((method) => method === "claude:customListing")).toHaveLength(4);
      expect(asked.filter((method) => method === "claude:sessions.list")).toHaveLength(6);
    } finally {
      for (const pair of clients) {
        await Effect.runPromise(pair.host.stop());
        await Effect.runPromise(pair.sdk.stop());
      }
    }
  });
});
