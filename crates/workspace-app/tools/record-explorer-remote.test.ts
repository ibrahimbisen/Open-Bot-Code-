// biome-ignore-all lint: fixture recorder, run by hand.
// Records the `remote` branches of the explorer channels (`explorer-handlers.ts`): the real handlers, registered and
// called through `ipcMain` as Electron does, for servers other than `local`, with a fake of the remote servers (server
// `s1` has the `explorer-v1` capability, `s2` has not; each route answers a good or a bad value) and a local explorer
// that must never be called. Also the answer checks of the routes (`isExplorerRoots` and the others of
// `ipc-explorer.ts`) on generated values: each valid sample and its variants (a key missing, `null`, another type,
// strings and lists at and past their limits).
//   PATH=<node 24>/bin:$PATH node_modules/.bin/vitest run --config crates/workspace-app/tools/vitest.config.ts
// crates/workspace-app/tests/explorer_remote.rs replays the fixture against codebot_workspace_app::explorer_remote.
// Long strings and lists are written as `{ "$repeat": text, "count": n }` and `{ "$fill": value, "count": n }`.
import { writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import {
  IPC_ENDPOINTS,
  isExplorerDirectory,
  isExplorerEntry,
  isExplorerEntryOrNull,
  isExplorerFile,
  isExplorerGitCommitFiles,
  isExplorerGitDiff,
  isExplorerGitLog,
  isExplorerGitStatus,
  isExplorerRoots,
  isExplorerWriteResult,
} from "@codebot/contracts/ipc";
import { sourceText } from "@codebot/i18n/source";
import { Effect } from "effect";
import { test, vi } from "vitest";

const electron = vi.hoisted(() => ({
  handlers: new Map<string, (event: unknown, payload: unknown) => unknown>(),
}));
vi.mock("electron", () => ({
  ipcMain: {
    handle: (channel: string, listener: (event: unknown, payload: unknown) => unknown) =>
      electron.handlers.set(channel, listener),
  },
}));

import { explorerIpcHandlers } from "../../../src/main/ipc/explorer-handlers";

const here = dirname(fileURLToPath(import.meta.url));
const out = join(here, "..", "tests", "fixtures", "explorer-remote.json");

type Marker = { $repeat: string; count: number } | { $fill: unknown; count: number };
const rep = (text: string, count: number): Marker => ({ $repeat: text, count });
const fill = (value: unknown, count: number): Marker => ({ $fill: value, count });
function expand(value: unknown): unknown {
  if (Array.isArray(value)) return value.map(expand);
  if (value && typeof value === "object") {
    const record = value as Record<string, unknown>;
    if (typeof record.$repeat === "string" && typeof record.count === "number")
      return record.$repeat.repeat(record.count);
    if ("$fill" in record && typeof record.count === "number")
      return Array.from({ length: record.count }, () => expand(record.$fill));
    return Object.fromEntries(Object.entries(record).map(([key, entry]) => [key, expand(entry)]));
  }
  return value;
}
const clone = <T>(value: T): T => (value === undefined ? value : JSON.parse(JSON.stringify(value)));

// Valid answers of each route; `bad` mode answers `{ bad: true }`.
const entry = { name: "a.txt", path: "/w/a.txt", kind: "file", size: 3, modifiedAt: 1700000000000, symlink: false };
const text = {
  content: "hi",
  encoding: "utf8",
  bom: false,
  lineEnding: "lf",
  mixedLineEndings: false,
  readOnly: false,
  truncated: false,
};
const file = {
  path: "/w/a.txt",
  name: "a.txt",
  mimeType: "text/plain",
  kind: "text",
  size: 2,
  modifiedAt: 1700000000000,
  text,
  url: "codebot-attachment://explorer/abc",
};
const gitFile = {
  path: "/w/a.txt",
  relativePath: "a.txt",
  index: "modified",
  worktree: null,
  originalPath: null,
  directory: false,
};
const branch = { name: "main", head: "abcd1234", upstream: "origin/main", ahead: 1, behind: 0 };
const commit = {
  hash: "abcdef0123456789",
  shortHash: "abcdef0",
  subject: "Fix",
  author: "A",
  authoredAt: 1700000000000,
  refs: ["HEAD -> main"],
  parents: ["0123abcd"],
};
const commitFile = { path: "/w/a.txt", relativePath: "a.txt", change: "renamed", originalPath: "/w/b.txt" };
const GOOD: Record<string, unknown> = {
  "/v1/explorer/roots": { roots: [{ path: "/w", name: "w" }], separator: "/" },
  "/v1/explorer/list": { path: "/w", entries: [entry], offset: 0, total: 1, more: false },
  "/v1/explorer/stat": entry,
  "/v1/explorer/read": file,
  "/v1/explorer/write": { outcome: "saved", encoding: "utf8", modifiedAt: 1, size: 2 },
  "/v1/explorer/create": entry,
  "/v1/explorer/rename": entry,
  "/v1/explorer/trash": { anything: true },
  "/v1/explorer/git/status": {
    state: "ready",
    root: "/w",
    repository: "/w",
    branch,
    files: [gitFile],
    truncated: false,
    repositories: ["/w"],
  },
  "/v1/explorer/git/log": { state: "ready", commits: [commit], more: true, allBranches: true },
  "/v1/explorer/git/commit-files": { state: "ready", files: [commitFile], truncated: false },
  "/v1/explorer/git/diff": {
    state: "ready",
    path: "/w/a.txt",
    original: "a",
    modified: null,
    binary: false,
    tooLarge: false,
  },
};

let mode: "good" | "bad" | "null" = "good";
let effects: unknown[] = [];
const UNSAFE = "The host returned data that this app could not safely use.";
const remoteServers = {
  supportsCapability: (serverId: string, capability: string) => {
    effects.push({ capability: { serverId, capability } });
    return serverId === "s1";
  },
  request: (serverId: string, path: string, decoder: (value: unknown) => unknown, init?: unknown) =>
    Effect.suspend(() => {
      effects.push({ request: { serverId, path, init: clone(init) } });
      const answer = mode === "good" ? clone(GOOD[path]) : mode === "null" ? null : { bad: true };
      try {
        return Effect.succeed(decoder(answer));
      } catch {
        // `RemoteServerClient.request` fails a refused answer with `error.remote.unsafeData`.
        return Effect.fail({ cause: new Error(UNSAFE) });
      }
    }),
};
const explorer = new Proxy(
  {},
  {
    get: () => {
      throw new Error("the local explorer was called");
    },
  },
);
const groups = explorerIpcHandlers({
  explorer: explorer as never,
  remoteServers: remoteServers as never,
  windowOf: () => null,
});
const endpoints = IPC_ENDPOINTS.explorer as Record<string, { channel: string }>;
for (const [name, bound] of Object.entries(groups.explorer as Record<string, (channel: string) => void>))
  bound(endpoints[name].channel);

const event = { sender: { id: 7, on: () => {}, once: () => {} }, senderFrame: { url: "codebot-app://app/index.html" } };
async function invoke(channel: string, params: unknown) {
  const listener = electron.handlers.get(channel);
  if (!listener) throw new Error(`no handler for ${channel}`);
  try {
    const answer = await listener(event, params);
    return { answer: answer === undefined ? null : clone(answer) };
  } catch (error) {
    if (!(error instanceof Error)) return { thrown: String(error) };
    return { error: { name: error.name, message: error.message } };
  }
}

const sc = { agentId: "a1" };
const long = (n: number) => rep("p", n);
const bads = [null, 5, "x", [], {}];
const scopes = [
  undefined,
  null,
  {},
  { agentId: "" },
  { agentId: 5 },
  { agentId: rep("i", 128) },
  { agentId: rep("i", 129) },
];
const paths = [undefined, null, 5, "", "a\0b", long(4096), long(4097), "/w/ok"];

/** The payloads of each channel: valid ones (with extra keys that the parsers drop) and invalid ones. */
function payloads(channel: string): unknown[] {
  const withScope = (rest: Record<string, unknown>) => [
    ...scopes.map((scope) => ({ scope, ...rest })),
    { scope: { agentId: "a1", extra: 1 }, ...rest, extra: true },
  ];
  const pathInputs = (rest: Record<string, unknown> = {}) => [
    ...bads,
    ...withScope({ path: "/w/a", ...rest }),
    ...paths.map((path) => ({ scope: sc, path, ...rest })),
  ];
  switch (channel) {
    case "explorer:roots":
    case "explorer:unwatch":
      return [...bads, ...scopes, { agentId: "a1", extra: 1 }];
    case "explorer:list":
      return [
        ...pathInputs(),
        ...[undefined, null, 0, 5, -1, 1.5, "1", 2 ** 53 - 1, 2 ** 53, 1e300, true].map((offset) => ({
          scope: sc,
          path: "/w",
          offset,
        })),
        { offset: -1 },
      ];
    case "explorer:stat":
    case "explorer:read":
    case "explorer:trash":
    case "explorer:reveal":
      return pathInputs();
    case "explorer:write": {
      const good = { content: "hi", encoding: "utf8", bom: false, lineEnding: "lf", expected: null };
      return [
        ...pathInputs(good),
        { scope: sc, path: "/w/a", ...good, expected: { modifiedAt: 1, size: 2, extra: 3 } },
        { scope: sc, path: "/w/a", ...good, expected: { modifiedAt: 1 } },
        { scope: sc, path: "/w/a", ...good, expected: undefined },
        { scope: sc, path: "/w/a", ...good, content: 5 },
        { scope: sc, path: "/w/a", ...good, content: rep("c", 1000) },
        ...["utf8", "utf16le", "utf16be", "latin1", "ascii", null].map((encoding) => ({
          scope: sc,
          path: "/w/a",
          ...good,
          encoding,
        })),
        ...["lf", "crlf", "cr"].map((lineEnding) => ({ scope: sc, path: "/w/a", ...good, lineEnding })),
        { scope: sc, path: "/w/a", ...good, bom: "no" },
        { scope: null, path: "/w/a", ...good, bom: "no" },
        { scope: sc, path: "", ...good, bom: "no" },
      ];
    }
    case "explorer:create":
      return [
        ...bads,
        ...withScope({ parent: "/w", name: "n", kind: "file" }),
        ...paths.map((parent) => ({ scope: sc, parent, name: "n", kind: "directory" })),
        ...[undefined, "", 5, rep("n", 255), rep("n", 256)].map((name) => ({
          scope: sc,
          parent: "/w",
          name,
          kind: "file",
        })),
        ...["file", "directory", "link", null].map((kind) => ({ scope: sc, parent: "/w", name: "n", kind })),
        { scope: null, parent: "", name: "", kind: "file" },
        { scope: null, parent: "", name: "n", kind: "file" },
      ];
    case "explorer:rename":
      return [
        ...pathInputs({ name: "n" }),
        ...[undefined, "", 5, rep("n", 255), rep("n", 256)].map((name) => ({ scope: sc, path: "/w/a", name })),
        { scope: null, path: "/w/a", name: "" },
      ];
    case "explorer:watch":
      return [
        ...bads,
        ...withScope({ expanded: ["/w"] }),
        ...[undefined, null, "x", [], ["/w", ""], ["a\0"], fill("/w", 1000), fill("/w", 1001), [long(4097)]].map(
          (expanded) => ({ scope: sc, expanded }),
        ),
        { scope: null, expanded: "x" },
      ];
    case "explorer:git-status":
    case "explorer:git-log":
    case "explorer:git-commit-files":
    case "explorer:git-diff": {
      const extra: Record<string, Record<string, unknown>> = {
        "explorer:git-status": { ignored: false },
        "explorer:git-log": { skip: 0, limit: 50 },
        "explorer:git-commit-files": { hash: "abcd" },
        "explorer:git-diff": { path: "/w/a", hash: null, originalPath: null },
      };
      const rest = extra[channel];
      const own: unknown[] = {
        "explorer:git-status": [true, false, null, "true", undefined].map((ignored) => ({
          scope: sc,
          root: "/w",
          ignored,
        })),
        "explorer:git-log": [
          ...[0, 3, -1, 1.5, 2 ** 53, "1", undefined].map((skip) => ({ scope: sc, root: "/w", skip, limit: 10 })),
          ...[0, 1, 200, 201, 2.5, undefined].map((limit) => ({ scope: sc, root: "/w", skip: 0, limit })),
          ...[true, false, undefined, null, "yes"].map((allBranches) => ({
            scope: sc,
            root: "/w",
            skip: 1,
            limit: 2,
            allBranches,
            extra: 1,
          })),
        ],
        "explorer:git-commit-files": ["abc", "abcd", "ABCD", "abcg", rep("a", 64), rep("a", 65), 5, undefined].map(
          (hash) => ({ scope: sc, root: "/w", hash }),
        ),
        "explorer:git-diff": [
          ...["abcd", null, "xyz", undefined].map((hash) => ({
            scope: sc,
            root: "/w",
            path: "/w/a",
            hash,
            originalPath: null,
          })),
          ...["/w/b", null, "", undefined].map((originalPath) => ({
            scope: sc,
            root: "/w",
            path: "/w/a",
            hash: null,
            originalPath,
          })),
          ...paths.map((path) => ({ scope: sc, root: "/w", path, hash: null, originalPath: null })),
          { scope: null, root: "/w", path: "", hash: null, originalPath: null },
          { scope: sc, root: "", path: "", hash: null, originalPath: null },
        ],
      }[channel] as unknown[];
      return [
        ...bads,
        ...withScope({ root: "/w", ...rest }),
        ...paths.map((root) => ({ scope: sc, root, ...rest })),
        ...[undefined, null, "", "/w/r", 5, "a\0"].map((repository) => ({
          scope: sc,
          root: "/w",
          repository,
          ...rest,
        })),
        { scope: null, root: "/w", repository: 5, ...rest },
        { scope: null, root: "", ...rest },
        ...own,
      ];
    }
    default:
      throw new Error(channel);
  }
}

/** Each step: a channel, its params, the answer mode of the fake servers, the result and the calls of the fake. */
async function steps() {
  const recorded: unknown[] = [];
  const run = async (channel: string, params: unknown, answers: typeof mode = "good") => {
    mode = answers;
    effects = [];
    const result = await invoke(channel, expand(params));
    recorded.push({
      channel,
      params: params === undefined ? "<undefined>" : params,
      mode: answers,
      ...result,
      effects,
    });
  };
  for (const endpoint of Object.values(endpoints)) {
    const channel = endpoint.channel;
    if (channel === "explorer:changed") continue;
    for (const payload of payloads(channel)) await run(channel, { serverId: "s1", payload });
    const valid = (payloads(channel) as unknown[]).find((payload) => {
      const value = payload as Record<string, unknown> | null;
      return value !== null && typeof value === "object" && (value.scope as { extra?: number })?.extra === 1;
    }) ?? { agentId: "a1", extra: 1 };
    await run(channel, { serverId: "s1", payload: valid }, "bad");
    await run(channel, { serverId: "s1", payload: valid }, "null");
    await run(channel, { serverId: "s2", payload: valid });
    await run(channel, { serverId: "s2", payload: null });
    await run(channel, { serverId: "s1", agentId: "x", payload: valid, other: 1 });
    for (const params of [
      undefined,
      null,
      "s1",
      {},
      { serverId: "" },
      { serverId: 5, payload: valid },
      { serverId: rep("s", 129), payload: valid },
      { serverId: rep("s", 128), payload: valid },
      { payload: valid },
    ])
      await run(channel, params);
  }
  return recorded;
}

/** The variants of a valid value: each key missing, `null`, another type, strings and lists at and past `limits`. */
function variants(value: unknown, limits: Record<string, number[]>, depth = 0): unknown[] {
  if (depth > 3 || value === null || typeof value !== "object") return [];
  const found: unknown[] = [];
  if (Array.isArray(value)) {
    if (value.length > 0)
      for (const inner of variants(value[0], limits, depth + 1)) found.push([inner, ...value.slice(1)]);
    return found;
  }
  const record = value as Record<string, unknown>;
  for (const [key, entry] of Object.entries(record)) {
    const swap = (next: unknown) => found.push({ ...record, [key]: next });
    const { [key]: _gone, ...rest } = record;
    found.push(rest);
    if (entry !== null) swap(null);
    if (typeof entry === "string") {
      swap(7);
      swap("");
      for (const count of limits[key] ?? []) swap(rep("t", count));
    } else if (typeof entry === "number") {
      swap("7");
      swap(-1);
      swap(1.5);
    } else if (typeof entry === "boolean") {
      swap(1);
      swap("true");
    } else if (Array.isArray(entry)) {
      swap({});
      for (const count of limits[key] ?? []) swap(fill(entry[0] ?? "/w", count));
      for (const inner of variants(entry, limits, depth + 1)) swap(inner);
    } else if (entry && typeof entry === "object") {
      swap([]);
      for (const inner of variants(entry, limits, depth + 1)) swap(inner);
    }
  }
  return found;
}

function decoderSamples() {
  const paths = [4096, 4097];
  const limits: Record<string, number[]> = {
    path: paths,
    root: paths,
    repository: paths,
    originalPath: paths,
    relativePath: paths,
    name: [2000, 2001, 4096, 4097],
    mimeType: [255, 256],
    subject: [2000, 2001],
    author: [2000, 2001],
    head: [2000, 2001],
    upstream: [2000, 2001],
    hash: [64, 65],
    shortHash: [3, 4, 64, 65],
    content: [5 * 1024 * 1024, 5 * 1024 * 1024 + 1],
    original: [2 * 1024 * 1024, 2 * 1024 * 1024 + 1],
    modified: [2 * 1024 * 1024, 2 * 1024 * 1024 + 1],
    roots: [64, 65],
    entries: [1000, 1001],
    files: [2000, 2001, 5000, 5001],
    commits: [200, 201],
    refs: [64, 65],
    parents: [16, 17],
    repositories: [20, 21],
  };
  const extraValues: Record<string, unknown[]> = {
    roots: [
      { roots: [], separator: "\\" },
      { roots: [], separator: "|" },
      { roots: [{ path: "/w", name: "" }], separator: "/" },
    ],
    entry: [null, { ...entry, kind: "directory" }, { ...entry, kind: "link" }, { ...entry, extra: 1 }],
    file: [
      { ...file, text: null, url: null },
      { ...file, url: "codebot-attachment://explorer/" },
      { ...file, url: `codebot-attachment://explorer/${"a".repeat(16384 - 30)}` },
      { ...file, url: `codebot-attachment://explorer/${"a".repeat(16384 - 29)}` },
      { ...file, url: "codebot-attachment://explorer/a b" },
      { ...file, url: "codebot-attachment://explorer/a b" },
      { ...file, url: "codebot-attachment://explorer/a\u0085b" },
      { ...file, url: "codebot-attachment://explorer/a﻿b" },
      { ...file, url: "codebot-attachment://explorer/a\nb" },
      { ...file, url: "codebot-attachment://explorer/é" },
      { ...file, url: "CODEBOT-attachment://explorer/a" },
      { ...file, url: "codebot-attachment://explorer/x", text: { ...text, encoding: "ascii" } },
      ...["image", "svg", "pdf", "audio", "video", "binary", "other"].map((kind) => ({ ...file, kind })),
    ],
    write: [
      { outcome: "conflict", exists: true, modifiedAt: 1, size: 2 },
      { outcome: "conflict", exists: "no", modifiedAt: 1, size: 2 },
      { outcome: "conflict", modifiedAt: 1, size: 2 },
      { outcome: "other", modifiedAt: 1, size: 2 },
      { outcome: "saved", encoding: "latin1", modifiedAt: 1, size: 2 },
    ],
    gitStatus: [
      { ...(GOOD["/v1/explorer/git/status"] as object), repositories: undefined },
      { state: "not-repository", root: "/w", repository: null, branch: null, files: [], truncated: true },
      { state: "git-missing", root: "/w", repository: null, branch: null, files: [], truncated: false },
      { state: "other", root: "/w", repository: null, branch: null, files: [], truncated: false },
      ...["added", "deleted", "renamed", "untracked", "conflicted", "ignored", "other"].map((change) => ({
        ...(GOOD["/v1/explorer/git/status"] as object),
        files: [{ ...gitFile, worktree: change }],
      })),
    ],
    gitLog: [
      { state: "ready", commits: [], more: false },
      { state: "ready", commits: [{ ...commit, hash: "ABCD" }], more: false },
      { state: "ready", commits: [{ ...commit, hash: "abc" }], more: false },
      { state: "ready", commits: [{ ...commit, parents: ["xyz1"] }], more: false },
      { state: "ready", commits: [{ ...commit, refs: [5] }], more: false },
    ],
    gitCommitFiles: [{ state: "ready", files: [{ ...commitFile, change: "other" }], truncated: false }],
    gitDiff: [{ ...(GOOD["/v1/explorer/git/diff"] as object), original: null, modified: "b" }],
  };
  const decoders: Record<string, [(value: unknown) => boolean, unknown]> = {
    roots: [isExplorerRoots, GOOD["/v1/explorer/roots"]],
    directory: [isExplorerDirectory, GOOD["/v1/explorer/list"]],
    entry: [isExplorerEntry, entry],
    entryOrNull: [isExplorerEntryOrNull, entry],
    file: [isExplorerFile, file],
    write: [isExplorerWriteResult, GOOD["/v1/explorer/write"]],
    gitStatus: [isExplorerGitStatus, GOOD["/v1/explorer/git/status"]],
    gitLog: [isExplorerGitLog, GOOD["/v1/explorer/git/log"]],
    gitCommitFiles: [isExplorerGitCommitFiles, GOOD["/v1/explorer/git/commit-files"]],
    gitDiff: [isExplorerGitDiff, GOOD["/v1/explorer/git/diff"]],
  };
  const samples: unknown[] = [];
  for (const [name, [guard, valid]] of Object.entries(decoders)) {
    const values = [valid, ...variants(valid, limits), ...(extraValues[name] ?? []), null, [], "x", 5, true];
    for (const value of values) samples.push({ decoder: name, value: clone(value), ok: guard(expand(clone(value))) });
  }
  return samples;
}

test("record the explorer's remote branches", async () => {
  const fixture = {
    note: "Recorded by crates/workspace-app/tools/record-explorer-remote.test.ts from the Electron handlers.",
    unsafe: UNSAFE,
    texts: {
      serverUnsupported: sourceText("error.explorer.serverUnsupported"),
      clientUnsupported: sourceText("error.explorer.clientUnsupported"),
    },
    answers: GOOD,
    steps: await steps(),
    decoders: decoderSamples(),
  };
  writeFileSync(out, `${JSON.stringify(fixture, null, 1)}\n`);
});
