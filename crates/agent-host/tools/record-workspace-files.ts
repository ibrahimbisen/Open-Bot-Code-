// biome-ignore-all lint: fixture recorder script, run by hand with bun; it feeds loose JSON to the code under test.
// Records tests/fixtures/workspace-files.json: what `src/backend/workspace-paths.ts` gives for the workspace and shared
// file calls of the agent host (`resolveSharedFile`, `resolveWorkspaceFile`, `listWorkspaceDirectory`).
//
// The recorder makes a folder tree in a new temporary folder (the `tree` of the fixture: folders, files with their
// sizes, symbolic links, and fixed change times), makes it the home folder (`os.homedir()`), and records each case:
// its result, or the error's message and Node `code`. Paths in the results start with `$ROOT` (the real path of the temporary folder). The Rust
// test (`tests/workspace_files.rs`) makes the same tree and compares.
//
// Run from the repo root:  ~/Developer/heavy-lock.sh ~/.bun/bin/bun crates/agent-host/tools/record-workspace-files.ts
import { mkdirSync, mkdtempSync, realpathSync, rmSync, symlinkSync, utimesSync, writeFileSync } from "node:fs";
import { mock } from "bun:test";
import * as realOs from "node:os";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { Effect, Result } from "effect";

const here = dirname(fileURLToPath(import.meta.url));
const out = join(here, "..", "tests", "fixtures");
mkdirSync(out, { recursive: true });

const ROOT = realpathSync(mkdtempSync(join(tmpdir(), "codebot-workspace-files-")));
// `os.homedir()` of bun does not read HOME, so the module is replaced: the home folder is the temporary folder.
mock.module("node:os", () => ({ ...realOs, homedir: () => ROOT }));

const { setAgentProjectContextSource } = await import("../../../src/backend/projects/project-context");
const { listWorkspaceDirectory, resolveSharedFile, resolveWorkspaceFile } = await import(
  "../../../src/backend/workspace-paths"
);

const AGENT_ID = "agent-1b4e28ba-2fa1-41d2-883f-0e9e6d8c8f11";
const LEGACY_ID = "bot-1b4e28ba-2fa1-41d2-883f-0e9e6d8c8f11";
const PROJECT_AGENT = "agent-project";
const WORKSPACE = `Agents/${AGENT_ID}`;

type Entry = { kind: "dir"; path: string } | { kind: "file"; path: string; size: number } | { kind: "link"; path: string; target: string };

const tree: Entry[] = [
  { kind: "dir", path: "shared" },
  { kind: "file", path: "shared/a.txt", size: 3 },
  { kind: "dir", path: "shared/dir" },
  { kind: "file", path: "shared/dir/b.md", size: 5 },
  { kind: "link", path: "shared/link-out", target: "../outside/secret.txt" },
  { kind: "dir", path: "outside" },
  { kind: "file", path: "outside/secret.txt", size: 7 },
  { kind: "dir", path: "outside/folder" },
  { kind: "dir", path: "Agents" },
  { kind: "dir", path: WORKSPACE },
  { kind: "file", path: `${WORKSPACE}/notes.md`, size: 11 },
  { kind: "file", path: `${WORKSPACE}/Notes2.md`, size: 1 },
  { kind: "file", path: `${WORKSPACE}/b10.txt`, size: 2 },
  { kind: "file", path: `${WORKSPACE}/b9.txt`, size: 2 },
  { kind: "file", path: `${WORKSPACE}/with space.txt`, size: 4 },
  { kind: "file", path: `${WORKSPACE}/100%.txt`, size: 4 },
  { kind: "file", path: `${WORKSPACE}/moved.txt`, size: 6 },
  { kind: "dir", path: `${WORKSPACE}/src` },
  { kind: "file", path: `${WORKSPACE}/src/main.rs`, size: 13 },
  { kind: "file", path: `${WORKSPACE}/src/lib.rs`, size: 8 },
  { kind: "dir", path: `${WORKSPACE}/sub` },
  { kind: "dir", path: `${WORKSPACE}/sub/deep` },
  { kind: "file", path: `${WORKSPACE}/sub/deep/x.txt`, size: 9 },
  { kind: "dir", path: `${WORKSPACE}/Zeta` },
  { kind: "dir", path: `${WORKSPACE}/alpha` },
  { kind: "link", path: `${WORKSPACE}/link-in`, target: "src" },
  { kind: "link", path: `${WORKSPACE}/link-ext`, target: "../../extra/e.txt" },
  { kind: "link", path: `${WORKSPACE}/link-bad`, target: "../../outside/secret.txt" },
  { kind: "link", path: `${WORKSPACE}/broken`, target: "nowhere" },
  { kind: "dir", path: "Bots" },
  { kind: "dir", path: `Bots/${LEGACY_ID}` },
  { kind: "file", path: `Bots/${LEGACY_ID}/old.txt`, size: 2 },
  { kind: "dir", path: "extra" },
  { kind: "file", path: "extra/e.txt", size: 10 },
  { kind: "file", path: "extra/only.txt", size: 12 },
  { kind: "dir", path: "extra/inner" },
  { kind: "dir", path: "extra2" },
  { kind: "file", path: "extra2/twice.txt", size: 1 },
  { kind: "dir", path: "extra3" },
  { kind: "file", path: "extra3/twice.txt", size: 1 },
  { kind: "dir", path: "work" },
  { kind: "file", path: "work/w.txt", size: 14 },
  { kind: "dir", path: "project" },
  { kind: "file", path: "project/p.txt", size: 15 },
  { kind: "dir", path: "project/pdir" },
];

// Every file and folder gets the same fixed change time (`mtimeMs` 1700000000500), set after the tree is made.
const MTIME_SECONDS = 1_700_000_000.5;

for (const entry of tree) {
  const path = join(ROOT, entry.path);
  if (entry.kind === "dir") mkdirSync(path);
  else if (entry.kind === "file") writeFileSync(path, "x".repeat(entry.size));
  else symlinkSync(entry.target, path);
}
for (const entry of [...tree].reverse()) {
  if (entry.kind !== "link") utimesSync(join(ROOT, entry.path), MTIME_SECONDS, MTIME_SECONDS);
}
utimesSync(ROOT, MTIME_SECONDS, MTIME_SECONDS);

setAgentProjectContextSource((agentId) =>
  agentId === PROJECT_AGENT
    ? {
        projectId: "p",
        projectName: "P",
        mainFolder: join(ROOT, "project"),
        workspace: join(ROOT, "project"),
        folders: [],
        accessLevel: "open",
        replyRule: null,
        instructions: "",
      }
    : null,
);

const placeholder = (value: unknown): unknown => JSON.parse(JSON.stringify(value ?? null).replaceAll(ROOT, "$ROOT"));
const expand = (value: string) => value.replaceAll("$ROOT", ROOT);
const expandList = (values: readonly string[] | undefined) => values?.map(expand);

const agents = {
  plain: { id: AGENT_ID, workspacePath: join(ROOT, WORKSPACE) },
  project: { id: PROJECT_AGENT, workspacePath: join(ROOT, WORKSPACE) },
};

interface Case {
  call: "shared" | "file" | "directory";
  input: string;
  agent?: keyof typeof agents;
  options?: {
    allowDirectory?: boolean;
    followLinks?: boolean;
    allowOutside?: boolean;
    allowedRoots?: string[];
    exactPath?: boolean;
    fileHistory?: string[];
    workFolders?: string[];
  };
}

const cases: Case[] = [
  // shared files
  { call: "shared", input: "a.txt" },
  { call: "shared", input: "Shared/dir/b.md" },
  { call: "shared", input: "~/CodeBot/Shared/a.txt" },
  { call: "shared", input: "CodeBot/Shared/dir\\b.md" },
  { call: "shared", input: "a.txt:5" },
  { call: "shared", input: "a.txt#L2-L4" },
  { call: "shared", input: "dir" },
  { call: "shared", input: "dir", options: { allowDirectory: true } },
  { call: "shared", input: "link-out" },
  { call: "shared", input: "link-out", options: { followLinks: true } },
  { call: "shared", input: "$ROOT/outside/secret.txt" },
  { call: "shared", input: "$ROOT/outside/secret.txt", options: { followLinks: true } },
  { call: "shared", input: "missing.txt" },
  { call: "shared", input: "missing.txt:3" },
  { call: "shared", input: "dir/b.md/x" },
  { call: "shared", input: "../outside/secret.txt" },
  // workspace files
  { call: "file", input: "notes.md" },
  { call: "file", input: " ./src/main.rs:12:3 " },
  { call: "file", input: "src/main.rs#L3-L9" },
  { call: "file", input: "with%20space.txt" },
  { call: "file", input: "100%.txt" },
  { call: "file", input: "missing.txt" },
  { call: "file", input: "missing.txt", options: { allowOutside: true } },
  { call: "file", input: "src" },
  { call: "file", input: "$ROOT/outside/secret.txt" },
  { call: "file", input: "$ROOT/outside/secret.txt", options: { allowOutside: true } },
  { call: "file", input: "$ROOT/outside/secret.txt", options: { allowedRoots: ["$ROOT/outside"] } },
  { call: "file", input: "$ROOT/outside/secret.txt", options: { allowedRoots: ["$ROOT/outside/secret.txt"] } },
  { call: "file", input: "only.txt", options: { allowedRoots: ["$ROOT/extra"] } },
  { call: "file", input: "only.txt:4", options: { allowedRoots: ["$ROOT/extra", "$ROOT/missing-root"] } },
  { call: "file", input: "twice.txt", options: { allowedRoots: ["$ROOT/extra2", "$ROOT/extra3"] } },
  { call: "file", input: "w.txt", options: { workFolders: ["$ROOT/work"] } },
  { call: "file", input: "w.txt", options: { workFolders: ["$ROOT/work"], exactPath: true } },
  { call: "file", input: "w.txt", options: { workFolders: ["$ROOT/work", "$ROOT/work"], allowOutside: true } },
  { call: "file", input: "deep/x.txt", options: { fileHistory: [`$ROOT/${WORKSPACE}/sub/deep/x.txt`] } },
  { call: "file", input: "../deep/x.txt", options: { fileHistory: [`$ROOT/${WORKSPACE}/sub/deep/x.txt`] } },
  { call: "file", input: "x.txt", options: { fileHistory: ["$ROOT/outside/x.txt", `$ROOT/${WORKSPACE}/sub/deep/x.txt`] } },
  { call: "file", input: "secret.txt", options: { fileHistory: ["$ROOT/outside/secret.txt"] } },
  { call: "file", input: "secret.txt", options: { fileHistory: ["$ROOT/outside/secret.txt"], allowOutside: true } },
  { call: "file", input: "../../outside/secret.txt" },
  { call: "file", input: "~/outside/secret.txt", options: { allowOutside: true } },
  { call: "file", input: "~/outside/secret.txt" },
  { call: "file", input: `$ROOT/Bots/${LEGACY_ID}/moved.txt` },
  { call: "file", input: `$ROOT/Bots/${LEGACY_ID}/old.txt` },
  { call: "file", input: `CodeBot/Agents/${AGENT_ID}/notes.md` },
  { call: "file", input: `~/CodeBot/Bots/${LEGACY_ID}/src/lib.rs` },
  { call: "file", input: "link-bad" },
  { call: "file", input: "link-bad", options: { allowOutside: true } },
  { call: "file", input: "link-ext", options: { allowedRoots: ["$ROOT/extra"] } },
  { call: "file", input: "broken" },
  { call: "file", input: "notes.md/x" },
  { call: "file", input: "p.txt", agent: "project" },
  { call: "file", input: "p.txt", agent: "project", options: { allowedRoots: ["$ROOT/project"] } },
  { call: "file", input: "notes.md", agent: "project", options: { allowedRoots: ["$ROOT/project"] } },
  // directories
  { call: "directory", input: "." },
  { call: "directory", input: "" },
  { call: "directory", input: ".", options: { allowOutside: true } },
  { call: "directory", input: "src" },
  { call: "directory", input: "sub/deep" },
  { call: "directory", input: "link-in" },
  { call: "directory", input: "notes.md" },
  { call: "directory", input: "$ROOT/extra", options: { allowedRoots: ["$ROOT/extra"] } },
  { call: "directory", input: "$ROOT/extra/inner", options: { allowedRoots: ["$ROOT/extra"] } },
  { call: "directory", input: "$ROOT/outside", options: { allowOutside: true } },
  { call: "directory", input: "$ROOT/outside" },
  { call: "directory", input: "missing" },
  { call: "directory", input: ".", agent: "project", options: { allowedRoots: ["$ROOT/project"] } },
  { call: "directory", input: "pdir", agent: "project", options: { allowedRoots: ["$ROOT/project"] } },
];

const results: unknown[] = [];
for (const entry of cases) {
  const options = entry.options ?? {};
  const agent = agents[entry.agent ?? "plain"];
  const input = expand(entry.input);
  const access = {
    ...(options.allowOutside !== undefined ? { allowOutside: options.allowOutside } : {}),
    ...(options.allowedRoots ? { allowedRoots: expandList(options.allowedRoots) } : {}),
  };
  const effect =
    entry.call === "shared"
      ? resolveSharedFile(join(ROOT, "shared"), input, {
          ...(options.allowDirectory !== undefined ? { allowDirectory: options.allowDirectory } : {}),
          ...(options.followLinks !== undefined ? { followLinks: options.followLinks } : {}),
        })
      : entry.call === "file"
        ? resolveWorkspaceFile(agent, input, {
            ...access,
            ...(options.exactPath !== undefined ? { exactPath: options.exactPath } : {}),
            ...(options.fileHistory ? { fileHistory: expandList(options.fileHistory) } : {}),
            ...(options.workFolders ? { workFolders: expandList(options.workFolders) } : {}),
          })
        : listWorkspaceDirectory(agent, input, access);
  const result = await Effect.runPromise(Effect.result(effect as Effect.Effect<unknown, { cause: unknown }>));
  if (Result.isSuccess(result)) {
    results.push({ ...entry, result: placeholder(result.success) });
  } else {
    const cause = result.failure.cause as { message?: string; code?: unknown };
    results.push({
      ...entry,
      error: {
        message: placeholder(cause?.message ?? String(cause)),
        code: typeof cause?.code === "string" ? cause.code : null,
      },
    });
  }
}

rmSync(ROOT, { recursive: true, force: true });

const fixture = { agentId: AGENT_ID, projectAgentId: PROJECT_AGENT, mtimeMs: MTIME_SECONDS * 1000, tree, cases: results };
const file = join(out, "workspace-files.json");
writeFileSync(file, `${JSON.stringify(fixture, null, 2)}\n`);
console.log(`wrote ${results.length} cases to ${file}`);
