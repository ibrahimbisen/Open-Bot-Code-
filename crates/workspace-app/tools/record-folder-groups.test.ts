// biome-ignore-all lint: fixture recorder, run by hand.
// Records the `agentFolders` and `channelFolders` channels of the Electron app: the real handlers
// (`agent-folder-handlers.ts`, `channel-folder-handlers.ts`) on the real services (`createAgentFolders`,
// `createChannelFolders`), registered and called through `ipcMain` as Electron does (trusted sender, `carryReference`),
// on a real folder tree, with fakes for the agent service, the channel service, the remote servers and the folder
// dialog (`electron` is mocked). Also the service's `browse` (the team API of this computer) and the remote answer
// checks (`remote-agent-decoding.ts`).
//   PATH=<node 24>/bin:$PATH node_modules/.bin/vitest run --config crates/workspace-app/tools/vitest.config.ts
// crates/workspace-app/tests/folder_groups.rs replays the fixture against codebot_workspace_app.
import { mkdirSync, mkdtempSync, realpathSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { IPC_ENDPOINTS } from "@codebot/contracts/ipc";
import { translateFor } from "@codebot/i18n";
import { sourceText } from "@codebot/i18n/source";
import { Effect } from "effect";
import { afterAll, expect, test, vi } from "vitest";
import { setChannelFolderSource } from "../../../src/backend/agent/workspace-sandbox";
import { setAgentProjectContextSource } from "../../../src/backend/projects/project-context";
import { createAgentFolders } from "../../../src/main/agent-folders";
import { createChannelFolders } from "../../../src/main/channel-folders";
import { agentFolderIpcHandlers } from "../../../src/main/ipc/agent-folder-handlers";
import { channelFolderIpcHandlers } from "../../../src/main/ipc/channel-folder-handlers";
import * as decoding from "../../../src/main/remote-agent-decoding";

const electron = vi.hoisted(() => ({
  handlers: new Map<string, (event: unknown, payload: unknown) => unknown>(),
  showOpenDialog: null as null | ((parent: unknown, options: unknown) => Promise<unknown>),
}));

vi.mock("electron", () => ({
  ipcMain: {
    handle: (channel: string, listener: (event: unknown, payload: unknown) => unknown) =>
      electron.handlers.set(channel, listener),
  },
  dialog: {
    showOpenDialog: (...args: unknown[]) =>
      args.length === 1 ? electron.showOpenDialog?.(null, args[0]) : electron.showOpenDialog?.(args[0], args[1]),
  },
}));

const here = dirname(fileURLToPath(import.meta.url));
const out = join(here, "..", "tests", "fixtures", "folder-groups.json");
const root = realpathSync(mkdtempSync(join(tmpdir(), "wsapp-folders-")));
const R = (path: string) => (path === "" ? root : join(root, path));
afterAll(() => rmSync(root, { recursive: true, force: true }));

// The folder tree, relative to the root (the replay makes the same tree).
const pad = (n: number, width: number) => String(n).padStart(width, "0");
const tree = {
  dirs: [
    "userdata/x",
    "codebot/agents/Shared/x",
    "codebot/agents/Shared/y",
    "codebot/agents/a1/sub",
    "codebot/agents/a2/w",
    "codebot/agents/a4",
    "work/site/src",
    "work/docs/a/b",
    "work/docs/c",
    "other",
    "proj/main/sub",
    "proj/ws/x",
    "proj/extra/z",
    "chan/one/z",
    "chan/two",
    "ext/ws3/inner",
    ...Array.from({ length: 41 }, (_, n) => `many/f${pad(n, 2)}/x`),
    "home/Documents",
    "home/Desktop",
    ...["b", "B2", "a10", "a2", "A1", "é", "e", "Zeta", ".hidden", "01", "1", "target", "Ångström", "ab", "z 2", "z 10", "_x", "-y"].map(
      (name) => `browse/${name}`,
    ),
    ...Array.from({ length: 502 }, (_, n) => `wide/d${pad(n, 3)}`),
  ],
  files: ["file.txt", "browse/file.txt", "browse/target-file"],
  links: [
    ["link-to-site", "work/site"],
    ["browse/link-dir", "browse/target"],
    ["browse/link-file", "browse/target-file"],
    ["browse/broken", "browse/nowhere"],
    ["link-to-browse", "browse"],
  ],
};
for (const dir of tree.dirs) mkdirSync(R(dir), { recursive: true });
for (const file of tree.files) writeFileSync(R(file), "x");
for (const [link, target] of tree.links) symlinkSync(R(target), R(link));

const joinedAt = "2026-01-01T00:00:00.000Z";
const initialAgents = [
  { id: "a1", name: "Ada", workspacePath: R("codebot/agents/a1"), access: "full", additionalFolders: [R("gone")] },
  {
    id: "a2",
    name: "Bob",
    workspacePath: R("codebot/agents/a2"),
    access: "workspace",
    additionalFolders: [R("work/docs")],
    excludedFolders: [],
  },
  { id: "a3", name: "Cy", workspacePath: R("ext/ws3"), access: "full" },
  { id: "a4", name: "Dee", workspacePath: R("codebot/agents/a4"), access: "workspace", additionalFolders: [] },
  { id: "a5", name: "Eve", workspacePath: R("codebot/agents/missing-ws"), access: "full", excludedFolders: null },
];
const projects: Record<string, unknown> = {
  a2: {
    projectId: "p1",
    projectName: "Apollo",
    mainFolder: R("proj/main"),
    workspace: R("proj/ws"),
    folders: [R("proj/main"), R("proj/extra")],
    accessLevel: "normal",
    replyRule: null,
    instructions: "",
  },
  a4: {
    projectId: "p2",
    projectName: "Gemini",
    mainFolder: R("proj/main"),
    workspace: R("proj/ws"),
    folders: [R("proj/main")],
    accessLevel: "open",
    replyRule: null,
    instructions: "",
  },
};
const memberFolders: Record<string, string[]> = { a2: [R("chan/one"), R("chan/two")] };
const initialChannels = [
  {
    id: "c1",
    name: "Design",
    members: [
      { agentId: "a1", joinedAt },
      { agentId: "a3", joinedAt },
    ],
    folders: [R("gone2")],
  },
  { id: "c2", name: "Empty", members: [] },
  { id: "c3", name: "One", members: [{ agentId: "a4", joinedAt }], folders: [R("other")] },
];

const clone = <T>(value: T): T => structuredClone(value);
const agents = new Map(initialAgents.map((agent) => [agent.id, clone(agent) as Record<string, unknown>]));
const channels = new Map(initialChannels.map((channel) => [channel.id, clone(channel) as Record<string, unknown>]));
let effects: unknown[] = [];

const LIST = { workspace: "/r/w", shared: "/r/s", folders: [{ path: "/r/p", found: true }], excluded: ["/r/p/x"] };
const BROWSE = {
  path: "/r",
  parentPath: null,
  entries: [{ name: "a", path: "/r/a" }],
  truncated: false,
  home: "/r",
  volumes: [{ name: "/", path: "/" }],
};
const CHANNEL_LIST = { folders: [{ path: "/r/c", found: false }] };
const remoteAnswers: Record<string, unknown> = {
  "/v1/admin/agents/folders": LIST,
  "/v1/admin/agents/folders/add": { outcome: "added", path: "/r/new", replaced: [], list: LIST },
  "/v1/admin/agents/folders/remove": { outcome: "removed", path: "/r/p", list: LIST },
  "/v1/admin/agents/folders/exclude": { outcome: "excluded", path: "/r/p/x", replaced: [], list: LIST },
  "/v1/admin/agents/folders/include": { outcome: "included", path: "/r/p/x", list: LIST },
  "/v1/admin/agents/folders/browse": BROWSE,
  "/v1/admin/channels/folders": CHANNEL_LIST,
  "/v1/admin/channels/folders/add": { outcome: "added", path: "/r/c2", replaced: [], list: CHANNEL_LIST },
  "/v1/admin/channels/folders/remove": { outcome: "removed", path: "/r/c", list: CHANNEL_LIST },
  "/v1/admin/channels/folders/browse": BROWSE,
};

const service = {
  listAgents: () => [...agents.values()].map(clone),
  updateAgent: (input: Record<string, unknown>) =>
    Effect.sync(() => {
      effects.push({ updateAgent: clone(input) });
      const { agentId, ...fields } = input;
      const agent = agents.get(agentId as string);
      if (!agent) throw new Error("Unknown agent.");
      const next = { ...agent, ...fields };
      agents.set(agentId as string, next);
      return clone(next);
    }),
  get sharedRoot() {
    return R("codebot/agents/Shared");
  },
  channels: {
    store: {
      get: (channelId: string) => {
        const channel = channels.get(channelId);
        if (!channel) throw new Error(sourceText("error.backend.channelNotFound"));
        return clone(channel);
      },
      exists: (channelId: string) => channels.has(channelId),
    },
    setFolders: (channelId: string, folders: readonly string[]) =>
      Effect.sync(() => {
        effects.push({ setFolders: { channelId, folders: [...folders] } });
        const channel = channels.get(channelId);
        if (!channel) throw new Error(sourceText("error.backend.channelNotFound"));
        const { folders: _old, ...rest } = channel;
        const next = folders.length ? { ...channel, folders: [...folders] } : rest;
        channels.set(channelId, next);
        return clone(next);
      }),
  },
};
const remoteServers = {
  supportsCapability: (serverId: string, capability: string) => {
    effects.push({ capability: { serverId, capability } });
    return serverId === "s1";
  },
  request: (serverId: string, path: string, decoder: (value: unknown) => unknown, init?: unknown) =>
    Effect.sync(() => {
      effects.push({ request: { serverId, path, init: clone(init) } });
      return decoder(clone(remoteAnswers[path]));
    }),
};
setAgentProjectContextSource((agentId) => (projects[agentId] as never) ?? null);
setChannelFolderSource((agentId) => memberFolders[agentId] ?? []);

const mainWindow = { main: true };
const translate = translateFor("en");
const agentFolders = createAgentFolders({ service: service as never, userDataPath: R("userdata") });
const channelFolders = createChannelFolders({
  service: service as never,
  userDataPath: R("userdata"),
  browse: agentFolders.browse,
});
const groups = {
  ...agentFolderIpcHandlers({
    folders: agentFolders,
    remoteServers: remoteServers as never,
    getMainWindow: () => mainWindow as never,
    translate,
  }),
  ...channelFolderIpcHandlers({
    folders: channelFolders,
    remoteServers: remoteServers as never,
    getMainWindow: () => mainWindow as never,
    translate,
  }),
};
for (const [group, handlers] of Object.entries(groups)) {
  const endpoints = (IPC_ENDPOINTS as Record<string, Record<string, { channel: string }>>)[group];
  for (const [name, bound] of Object.entries(handlers as Record<string, (channel: string) => void>)) {
    bound(endpoints[name].channel);
  }
}

// The scripted answers of the folder dialog, in order; a held one waits for `release`.
let dialogAnswers: unknown[] = [];
let held: ((answer: unknown) => void) | null = null;
electron.showOpenDialog = (parent, options) => {
  expect(parent).toBe(mainWindow);
  effects.push({ dialog: clone(options) });
  const answer = dialogAnswers.shift();
  if (answer === "hold") return new Promise((resolve) => (held = resolve));
  return Promise.resolve(answer);
};

const event = { senderFrame: { url: "codebot-app://app/index.html" } };
async function invoke(channel: string, params: unknown) {
  const listener = electron.handlers.get(channel);
  if (!listener) throw new Error(`no handler for ${channel}`);
  try {
    return { answer: clone(await listener(event, params)) };
  } catch (error) {
    const failure = error as Error;
    return { error: { name: failure.name, message: failure.message } };
  }
}

interface Step {
  channel: string;
  params: unknown;
  dialog?: unknown[];
}
const steps: unknown[] = [];
async function run(step: Step) {
  effects = [];
  dialogAnswers = [...(step.dialog ?? [])];
  const result = await invoke(step.channel, step.params);
  expect(dialogAnswers).toEqual([]);
  steps.push({ ...step, ...result, effects });
}
/** Two choose calls: the first one's dialog stays open while the second runs, then answers `answer`. */
async function overlap(first: Step, second: Step, answer: unknown) {
  effects = [];
  dialogAnswers = ["hold"];
  const pending = invoke(first.channel, first.params);
  while (!held) await new Promise((resolve) => setTimeout(resolve, 1));
  const during = await invoke(second.channel, second.params);
  const release = held as (answer: unknown) => void;
  held = null;
  release(answer);
  const result = await pending;
  steps.push({ overlap: { first, second, answer, firstResult: result, secondResult: during }, effects });
}

const local = (payload: unknown) => ({ serverId: "local", payload });
const on = (serverId: string, payload: unknown) => ({ serverId, payload });
const folder = (agentId: string, path: string, replace?: string) =>
  replace === undefined ? { agentId, path } : { agentId, path, replace };
const cancel = { canceled: true, filePaths: [] };
const pick = (path: string) => ({ canceled: false, filePaths: [path] });

const A = {
  list: "agent:folders:list",
  choose: "agent:folders:choose",
  add: "agent:folders:add",
  remove: "agent:folders:remove",
  chooseExclusion: "agent:folders:exclusions:choose",
  exclude: "agent:folders:exclusions:add",
  include: "agent:folders:exclusions:remove",
  browse: "agent:folders:browse",
};
const C = {
  list: "agent:channel-folders:list",
  choose: "agent:channel-folders:choose",
  add: "agent:channel-folders:add",
  remove: "agent:channel-folders:remove",
  browse: "agent:channel-folders:browse",
};

async function agentSteps() {
  // Reading and the request checks.
  await run({ channel: A.list, params: local("a1") });
  await run({ channel: A.list, params: local("a5") });
  await run({ channel: A.list, params: local("nope") });
  for (const params of [
    null,
    "a1",
    [],
    { payload: "a1" },
    { serverId: "local" },
    { serverId: "", payload: "a1" },
    { serverId: "   ", payload: "a1" },
    { serverId: 7, payload: "a1" },
    { serverId: "x".repeat(129), payload: "a1" },
    local(""),
    local("  ﻿ "),
    local(5),
    local("a".repeat(128)),
    local("\u{1f600}".repeat(65)),
  ])
    await run({ channel: A.list, params });
  // Adding: refusals, coverage, protection, replacing.
  for (const path of [R("missing"), R("file.txt"), R("work/site"), R("link-to-site"), R("work/site/src")])
    await run({ channel: A.add, params: local(folder("a1", path)) });
  for (const path of [
    R("codebot/agents/a1/sub"),
    R("codebot/agents/Shared/x"),
    R("codebot/agents/a2"),
    R("userdata/x"),
    R(""),
    "/",
    R("work"),
  ])
    await run({ channel: A.add, params: local(folder("a1", path)) });
  await run({ channel: A.add, params: local(folder("a1", R("work/docs"), R("work"))) });
  await run({ channel: A.add, params: local(folder("a1", R("other"), "/nope")) });
  await run({ channel: A.remove, params: local(folder("a1", R("other"))) });
  await run({ channel: A.remove, params: local(folder("a1", R("other"))) });
  await run({ channel: A.add, params: local(folder("a1", R("other"), "")) });
  await run({ channel: A.add, params: local(folder("nope", R("other"))) });
  for (const payload of [
    null,
    { agentId: "a1" },
    { agentId: "a1", path: "" },
    { agentId: "", path: R("other") },
    { agentId: "a1", path: R("other"), replace: null },
    { agentId: "a1", path: R("other"), replace: 5 },
    { agentId: "a1", path: "x".repeat(4097) },
    { agentId: "a".repeat(129), path: R("other") },
  ])
    await run({ channel: A.add, params: local(payload) });
  // Exclusions.
  for (const path of [
    R("work/docs"),
    R("work/site"),
    R("missing"),
    R("work/docs/a/b"),
    R("work/docs/a"),
    R("work/docs/a/b"),
    R("codebot/agents/a1/sub"),
    R("codebot/agents/Shared/x"),
  ])
    await run({ channel: A.exclude, params: local(folder("a1", path)) });
  await run({ channel: A.include, params: local(folder("a1", R("work/docs/a"))) });
  await run({ channel: A.include, params: local(folder("a1", R("work/docs/a"))) });
  await run({ channel: A.include, params: local({ agentId: "a1", path: "" }) });
  // An agent in a project (workspace access) and one in an open project.
  for (const path of [
    R("proj/extra/z"),
    R("chan/one/z"),
    R("codebot/agents/a2/w"),
    R("proj/ws/x"),
    R("proj/main"),
    R("chan/two"),
  ])
    await run({ channel: A.exclude, params: local(folder("a2", path)) });
  for (const path of [R("proj/main/sub"), R("proj/ws/x"), R("codebot/agents/Shared/y"), R("codebot/agents/a2/w"), R("chan/one")])
    await run({ channel: A.add, params: local(folder("a2", path)) });
  for (const path of [R("codebot/agents/Shared/y"), R("proj/ws/x"), R("proj/main/sub")])
    await run({ channel: A.add, params: local(folder("a4", path)) });
  // The limits (32 folders, 32 exclusions) and a folder that holds them all.
  for (let n = 0; n <= 32; n += 1) await run({ channel: A.add, params: local(folder("a3", R(`many/f${pad(n, 2)}`))) });
  for (let n = 0; n <= 32; n += 1)
    await run({ channel: A.exclude, params: local(folder("a3", R(`many/f${pad(n, 2)}/x`))) });
  await run({ channel: A.add, params: local(folder("a3", R("many"))) });
  await run({ channel: A.list, params: local("a3") });
  // The folder dialogs.
  await run({ channel: A.choose, params: { agentId: "a1" }, dialog: [cancel] });
  await run({ channel: A.choose, params: { agentId: "a1" }, dialog: [{ canceled: false, filePaths: [] }] });
  await run({ channel: A.choose, params: { agentId: "a1", replace: R("other") }, dialog: [pick(R("work/site"))] });
  await run({ channel: A.choose, params: { agentId: "a1", replace: "" }, dialog: [cancel] });
  await run({ channel: A.choose, params: { agentId: "nope" } });
  for (const params of [null, "a1", { agentId: "" }, { agentId: "a1", replace: null }])
    await run({ channel: A.choose, params });
  await overlap(
    { channel: A.choose, params: { agentId: "a1" } },
    { channel: A.choose, params: { agentId: "a2" } },
    pick(R("missing")),
  );
  await run({ channel: A.chooseExclusion, params: "a1", dialog: [cancel] });
  await run({ channel: A.chooseExclusion, params: "a4", dialog: [cancel] });
  await run({ channel: A.chooseExclusion, params: "a3", dialog: [pick(R("many/f00/x"))] });
  await run({ channel: A.chooseExclusion, params: "a1", dialog: [pick(R("work/docs/c"))] });
  await run({ channel: A.chooseExclusion, params: "nope" });
  await run({ channel: A.chooseExclusion, params: "" });
  await run({ channel: A.chooseExclusion, params: null });
  // Browsing is for other computers only.
  await run({ channel: A.browse, params: local({ agentId: "a1", path: null }) });
  await run({ channel: A.browse, params: local({ agentId: "a1", path: R("work") }) });
  await run({ channel: A.browse, params: local({ agentId: "a1", path: "" }) });
  await run({ channel: A.browse, params: local({ agentId: "a1" }) });
  // Other servers.
  for (const [channel, payload] of [
    [A.list, "a1"],
    [A.add, folder("a1", "/r/new")],
    [A.remove, folder("a1", "/r/p")],
    [A.exclude, folder("a1", "/r/p/x")],
    [A.include, folder("a1", "/r/p/x")],
    [A.browse, { agentId: "a1", path: null }],
  ] as const) {
    await run({ channel, params: on("s2", payload) });
    await run({ channel, params: on("s1", payload) });
  }
  await run({ channel: A.add, params: on("s1", folder("a1", "/r/new", "/r/old")) });
  await run({ channel: A.browse, params: on("s1", { agentId: "a1", path: "/r/a" }) });
  await run({ channel: A.add, params: on("s1", { agentId: "a1" }) });
}

async function channelSteps() {
  await run({ channel: C.list, params: local("c1") });
  await run({ channel: C.list, params: local("c2") });
  await run({ channel: C.list, params: local("nope") });
  await run({ channel: C.list, params: local("") });
  for (const path of [
    R("missing"),
    R("file.txt"),
    R("work/site"),
    R("work/site/src"),
    R("link-to-site"),
    R("ext"),
    R("ext/ws3/inner"),
    R("codebot/agents/a1/sub"),
    R("codebot/agents/Shared"),
    R("userdata"),
    R(""),
    "/",
    R("work"),
  ])
    await run({ channel: C.add, params: local({ channelId: "c1", path }) });
  for (let n = 0; n <= 8; n += 1) await run({ channel: C.add, params: local({ channelId: "c2", path: R(`many/f${pad(n, 2)}`) }) });
  await run({ channel: C.add, params: local({ channelId: "c2", path: R("many") }) });
  await run({ channel: C.remove, params: local({ channelId: "c2", path: R("many") }) });
  await run({ channel: C.remove, params: local({ channelId: "c2", path: R("many") }) });
  await run({ channel: C.remove, params: local({ channelId: "c3", path: R("other") }) });
  await run({ channel: C.list, params: local("c3") });
  await run({ channel: C.add, params: local({ channelId: "nope", path: R("other") }) });
  for (const payload of [null, { channelId: "c1" }, { channelId: "c1", path: "" }, { channelId: "", path: R("x") }])
    await run({ channel: C.add, params: local(payload) });
  await run({ channel: C.choose, params: "c1", dialog: [cancel] });
  await run({ channel: C.choose, params: "c3", dialog: [pick(R("chan/two"))] });
  await run({ channel: C.choose, params: "nope" });
  await run({ channel: C.choose, params: "" });
  await run({ channel: C.choose, params: null });
  await overlap({ channel: C.choose, params: "c1" }, { channel: A.choose, params: { agentId: "a1" } }, cancel);
  await run({ channel: C.browse, params: local({ channelId: "c1", path: null }) });
  await run({ channel: C.browse, params: local({ channelId: "c1", path: 5 }) });
  for (const [channel, payload] of [
    [C.list, "c1"],
    [C.add, { channelId: "c1", path: "/r/c2" }],
    [C.remove, { channelId: "c1", path: "/r/c" }],
    [C.browse, { channelId: "c1", path: "/r/a" }],
  ] as const) {
    await run({ channel, params: on("s2", payload) });
    await run({ channel, params: on("s1", payload) });
  }
}

async function browseSteps() {
  const home = R("home");
  const previous = process.env.HOME;
  process.env.HOME = home;
  const results: unknown[] = [];
  try {
    // Not "/" (its folders differ from one computer to the next); the root's parent is recorded as `<parent>`.
    for (const path of [null, R("browse"), R("link-to-browse"), R("wide"), R("work/site/src"), R("missing"), R("file.txt"), R("")]) {
      const answer = (await agentFolders.browse(path)) as Record<string, unknown> | null;
      if (answer) {
        expect(Array.isArray(answer.volumes)).toBe(true);
        delete answer.volumes;
      }
      results.push({ path, answer });
    }
  } finally {
    process.env.HOME = previous;
  }
  return results;
}

function decoderSamples() {
  const long = "\u{1f600}".repeat(2_049);
  const fits = "\u{1f600}".repeat(2_048);
  const lists = [
    LIST,
    { ...LIST, excluded: [] },
    { ...LIST, workspace: fits },
    { ...LIST, workspace: long },
    { ...LIST, shared: 5 },
    { ...LIST, folders: [{ path: "/a" }] },
    { ...LIST, folders: [{ path: "/a", found: "yes" }] },
    { ...LIST, folders: Array.from({ length: 32 }, (_, n) => ({ path: `/f${n}`, found: false })) },
    { ...LIST, folders: Array.from({ length: 33 }, (_, n) => ({ path: `/f${n}`, found: false })) },
    { ...LIST, excluded: Array.from({ length: 33 }, (_, n) => `/x${n}`) },
    { ...LIST, excluded: [5] },
    { ...LIST, folders: null },
    [],
    null,
    "x",
  ];
  const changes = [
    { outcome: "cancelled", list: LIST },
    { outcome: "cancelled" },
    { outcome: "added", path: "/a", replaced: [], list: LIST },
    { outcome: "added", path: "/a", list: LIST },
    { outcome: "replaced", path: "/a", list: LIST },
    { outcome: "removed", path: "/a", list: LIST },
    { outcome: "removed", list: LIST },
    { outcome: "covered", path: "/a", coverage: { reason: "in-shared", folder: "/s" }, list: LIST },
    { outcome: "covered", path: "/a", coverage: { reason: "elsewhere", folder: "/s" }, list: LIST },
    { outcome: "covered", path: "/a", folder: "/s", list: LIST },
    { outcome: "refused", path: "/a", refusal: "protected", list: LIST },
    { outcome: "refused", path: "/a", refusal: "outside", list: LIST },
    { outcome: "refused", path: "/a", refusal: "root", list: LIST },
    { outcome: "refused", path: "/a", refusal: "limit", list: LIST },
    { outcome: "excluded", path: "/a", replaced: ["/b"], list: LIST },
    { outcome: "included", path: "/a", list: LIST },
    { outcome: "added", path: "/a", replaced: Array.from({ length: 9 }, (_, n) => `/r${n}`), list: CHANNEL_LIST },
    { outcome: "added", path: "/a", replaced: [], list: CHANNEL_LIST },
    { outcome: "covered", path: "/a", folder: "/s", list: CHANNEL_LIST },
    { outcome: "refused", path: "/a", refusal: "missing", list: CHANNEL_LIST },
    { outcome: "removed", path: long, list: CHANNEL_LIST },
    { outcome: "other", path: "/a", list: LIST },
    [],
    null,
  ];
  const browses = [
    BROWSE,
    { ...BROWSE, parentPath: "/" },
    { ...BROWSE, parentPath: undefined },
    { ...BROWSE, truncated: 0 },
    { ...BROWSE, entries: Array.from({ length: 500 }, (_, n) => ({ name: `d${n}`, path: `/d${n}` })) },
    { ...BROWSE, entries: Array.from({ length: 501 }, (_, n) => ({ name: `d${n}`, path: `/d${n}` })) },
    { ...BROWSE, volumes: Array.from({ length: 33 }, (_, n) => ({ name: `v${n}`, path: `/v${n}` })) },
    { ...BROWSE, entries: [{ name: "a" }] },
    { ...BROWSE, home: null },
  ];
  const channelLists = [
    CHANNEL_LIST,
    { folders: [] },
    { folders: Array.from({ length: 9 }, (_, n) => ({ path: `/c${n}`, found: true })) },
    { folders: [{ path: "/c", found: 1 }] },
    {},
  ];
  const decoders: Record<string, [(value: unknown) => unknown, unknown[]]> = {
    agentFolderList: [decoding.decodeRemoteAgentFolderList, lists],
    agentFolderChange: [decoding.decodeRemoteAgentFolderChange, changes],
    agentExclusionChange: [decoding.decodeRemoteAgentExclusionChange, changes],
    agentFolderBrowse: [decoding.decodeRemoteAgentFolderBrowse, browses],
    channelFolderList: [decoding.decodeRemoteChannelFolderList, [...channelLists, ...lists]],
    channelFolderChange: [decoding.decodeRemoteChannelFolderChange, changes],
  };
  const samples: unknown[] = [];
  for (const [name, [decode, values]] of Object.entries(decoders)) {
    for (const value of values) {
      // JSON has no `undefined`: a sample with an undefined field is recorded without the field.
      const sent = JSON.parse(JSON.stringify(value ?? null));
      try {
        decode(sent);
        samples.push({ decoder: name, value: sent, ok: true });
      } catch (error) {
        samples.push({ decoder: name, value: sent, ok: false, error: (error as Error).message });
      }
    }
  }
  return samples;
}

test("record the agent folder and channel folder channels", async () => {
  delete process.env.ELECTRON_RENDERER_URL;
  await agentSteps();
  const agentRecord = steps.splice(0);
  await channelSteps();
  const channelRecord = steps.splice(0);
  const fixture = {
    note: "Recorded by crates/workspace-app/tools/record-folder-groups.test.ts; <root> is the folder tree's root, <parent> its parent.",
    tree,
    agents: initialAgents,
    projects,
    memberFolders,
    channels: initialChannels,
    sharedRoot: R("codebot/agents/Shared"),
    userData: R("userdata"),
    home: R("home"),
    remoteAnswers,
    agentSteps: agentRecord,
    channelSteps: channelRecord,
    browse: await browseSteps(),
    decoders: decoderSamples(),
  };
  const text = JSON.stringify(fixture, null, 1).split(root).join("<root>").split(dirname(root)).join("<parent>");
  writeFileSync(out, `${text}\n`);
});
