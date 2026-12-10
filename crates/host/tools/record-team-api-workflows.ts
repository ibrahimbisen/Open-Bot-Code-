// biome-ignore-all lint: fixture recorder, run by hand with bun.
// Records the workflow routes of the TypeScript Team API server (`route-workflows.ts`, `route-workflow-folders.ts`,
// `workflow-visibility.ts`): a real `TeamApiServer` on a loopback port with a real `TeamStore` and a real
// `AgentAccessStore`, over scripted workflows (`WORLD`: the same answers the Rust replay's workflows give), so the
// route checks, the visibility, the clipping and the errors are what is compared; the workflow service itself has
// its own parity test (`src/main/rust-bridge/workflows-parity.test.ts`). Writes `tests/fixtures/team-api-workflows.json`;
// the core test of `crates/core/src/channels/host/team_routes.rs` replays it against the Rust server. Owner SRV2.
// Run (the data goes under `$OBC/data/srv2/`, removed at the end):
//   $OBC/tools/heavy.sh ~/.bun/bin/bun crates/host/tools/record-team-api-workflows.ts
// Placeholders: `<token>`, `<memberToken>`, `<invite>` (as `record-team-api.ts`); in answers also UUIDs and ISO times.

import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { request as httpRequest } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { plugin } from "bun";

const APP_VERSION = "1.2.3";
const OWNER = { username: "owner", password: "correct horse battery" };

plugin({
  name: "team-api-electron-boundary",
  setup(build) {
    class Inert {}
    build.module("electron", () => ({
      loader: "object",
      exports: {
        app: { getPath: () => tmpdir(), getVersion: () => APP_VERSION, isPackaged: false, on: () => undefined },
        BrowserWindow: Object.assign(class extends Inert {}, { getAllWindows: () => [] }),
        MessageChannelMain: class extends Inert {},
        Notification: Object.assign(class extends Inert {}, { isSupported: () => false }),
        clipboard: {},
        dialog: {},
        ipcMain: { handle: () => undefined, removeHandler: () => undefined, on: () => undefined },
        nativeImage: {},
        net: {},
        powerMonitor: { on: () => undefined },
        safeStorage: { isEncryptionAvailable: () => false },
        screen: {},
        session: {},
        shell: { openExternal: async () => undefined },
        systemPreferences: {},
        webContents: { getAllWebContents: () => [] },
      },
    }));
  },
});

const { Effect } = await import("effect");
const { AgentService } = await import("../../../src/backend/agent-service");
const { AgentStore } = await import("../../../src/backend/agent-store");
const { CodeBotDatabase } = await import("../../../src/backend/codebot-database");
const { runCauseEffect } = await import("../../../src/backend/effect-boundary");
const { MailboxStore } = await import("../../../src/backend/mailbox-store");
const { SidebarLayoutStore } = await import("../../../src/backend/sidebar-layout-store");
const { WorkflowFolderChangeRefused } = await import("../../../src/backend/workflow-folders-store");
const { WorkflowStoreError } = await import("../../../src/backend/workflows/workflow-store");
const { AGENT_ACCESS_FILE, AgentAccessStore } = await import("../../../src/main/agent-access-store");
const { TeamApiServer } = await import("../../../src/main/team-api-server");
const { TeamStore } = await import("../../../src/main/team-store");
const { sourceText } = await import("@codebot/i18n/source");

const unused = () => Effect.die(new Error("Not used by this recording."));
const inert = (answers: Record<string, unknown>) =>
  new Proxy(
    {},
    {
      get: (_target, key) =>
        typeof key === "string" && key in answers
          ? answers[key]
          : key === "then"
            ? undefined
            : key === "onChanged" || key === "onControlChanged" || key === "onDocumentChanged"
              ? () => () => {}
              : unused,
    },
  );
const agentBrowser = inert({
  listTabs: () => [],
  toolCanUseTab: () => false,
  userControlTabFor: () => null,
  agentTab: () => null,
  close: () => Effect.void,
  clearAgentSession: () => Effect.void,
});
const teamBrowser = inert({
  listTabs: () => [],
  getControlState: () => ({ sessions: [] }),
  getDisplayState: () => ({ tabs: [], activeTabId: null }),
  isPrivate: () => false,
  releaseUserControlHeldBy: () => {},
  releaseUserControl: () => {},
  releaseUserControlRefused: () => {},
});

// The scripted world: the agents, the access levels of members, and every answer of the workflows.
const TIME = "2026-11-01T10:00:00.000Z";
const agent = (id: string) => ({
  id,
  provider: "codex",
  name: id,
  title: "Helper",
  description: "d",
  notifications: true,
  model: "gpt-5.1",
  reasoningEffort: "high",
  threadId: `thread-${id}`,
  workspacePath: "/w",
  preview: "hi",
  updatedAt: TIME,
  avatarSeed: "seed:1",
  avatarHue: 30,
  avatarUrl: null,
});
const point = { x: 0, y: 0 };
const node = (id: string, kind: string, fields: Record<string, unknown>) => ({ id, kind, at: point, fields });
const edge = (id: string, from: string, to: string) => ({ id, from, to, type: "text" });
const graph = (nodes: unknown[], edges: unknown[] = []) => ({ nodes, edges, strokes: [] });
const trigger = node("t", "trigger", { trigger: "manual" });
const notify = node("o", "output", { target: "notify" });
const withAgent = (agentId: string) =>
  graph(
    [trigger, node("a", "agent", { agentId, task: "Check it." }), notify],
    [edge("e1", "t", "a"), edge("e2", "a", "o")],
  );
const GRAPHS = {
  plain: graph([trigger, node("m", "llm", { prompt: "Read." }), notify], [edge("e1", "t", "m"), edge("e2", "m", "o")]),
  chat: withAgent("agent-chat"),
  view: withAgent("agent-view"),
  none: withAgent("agent-none"),
  ghost: withAgent("agent-ghost"),
  admin: graph([trigger, node("o", "output", { target: "slack" })], [edge("e1", "t", "o")]),
  place: graph(
    [trigger, node("o", "output", { target: "channel", connectionId: "c1", placeId: "p1" })],
    [edge("e1", "t", "o")],
  ),
};
const summary = (id: string, title: string) => ({ id, title, steps: 3, updatedAt: TIME, lastRun: null });
const detail = (id: string, graph: unknown, extra: Record<string, unknown> = {}) => ({
  summary: summary(id, id),
  graph,
  revision: 1,
  triggers: [{ nodeId: "t", type: "manual", nextDueAt: null, webhookUrl: "https://hooks.test/w" }],
  ...extra,
});
const DETAILS: Record<string, unknown> = {
  "wf-plain": detail("wf-plain", GRAPHS.plain),
  "wf-chat": detail("wf-chat", GRAPHS.chat),
  "wf-view": detail("wf-view", GRAPHS.view),
  "wf-none": detail("wf-none", GRAPHS.none),
  "wf-ghost": detail("wf-ghost", GRAPHS.ghost),
  "wf-admin": detail("wf-admin", GRAPHS.admin),
  "wf-newer": detail("wf-newer", GRAPHS.plain, { needsNewerApp: true }),
  "wf-boom": detail("wf-boom", GRAPHS.plain),
};
const step = (id: string, agentId: string | null, output: string | null) => ({
  id,
  workflowId: "wf-chat",
  runId: "run-chat",
  nodeId: "a",
  attempt: 1,
  agentId,
  status: "done",
  output,
  branch: null,
  error: null,
  startedAt: TIME,
  endedAt: TIME,
});
const run = (id: string, workflowId: string, long: boolean) => ({
  run: {
    id,
    workflowId,
    number: 1,
    triggerNodeId: "t",
    source: "manual",
    status: "done",
    error: long ? "e".repeat(32_005) : null,
    startedAt: TIME,
    endedAt: TIME,
  },
  steps: [step("step-long", "agent-chat", long ? "o".repeat(32_010) : "o"), step("step-short", null, "short")],
});
const mediaModel = (id: string, provider: string, aspects: string[]) => ({
  id,
  provider,
  providerModel: `p-${id}`,
  name: id,
  maker: "Maker",
  kinds: ["image"],
  aspects,
  durations: [],
  resolutions: [],
  transparent: false,
  options: [],
  inputs: [],
  modes: [],
});
const WORLD = {
  agents: ["agent-manage", "agent-chat", "agent-view", "agent-none"].map(agent),
  access: {
    revision: 1,
    everyone: { "agent-manage": "manage", "agent-chat": "chat", "agent-view": "view" },
    roles: [],
  },
  list: Object.entries(DETAILS).map(([, value]) => {
    const { summary, graph, needsNewerApp } = value as { summary: unknown; graph: unknown; needsNewerApp?: boolean };
    return needsNewerApp ? { summary, graph, needsNewerApp } : { summary, graph };
  }),
  details: DETAILS,
  created: detail("wf-new", GRAPHS.plain),
  renamed: summary("wf-plain", "Renamed"),
  paused: { ...summary("wf-plain", "wf-plain"), paused: true },
  versions: [{ id: "v1", at: TIME, kind: "save", revision: 1 }],
  run: run("run-chat", "wf-chat", true),
  started: run("run-chat", "wf-chat", false),
  step: step("step-1", "agent-chat", "ok"),
  page: { runs: [run("run-chat", "wf-chat", false)], soloSteps: [step("step-solo", null, "solo")], nextBefore: null },
  scopes: {
    "run-plain": { workflowId: "wf-plain", agentIds: [] },
    "run-chat": { workflowId: "wf-chat", agentIds: ["agent-chat"] },
    "run-view": { workflowId: "wf-view", agentIds: ["agent-view"] },
    "step-plain": { workflowId: "wf-plain", agentIds: [] },
    "step-chat": { workflowId: "wf-chat", agentIds: ["agent-chat"] },
    "step-none": { workflowId: "wf-none", agentIds: ["agent-none"] },
    "step-ghost": { workflowId: "wf-plain", agentIds: ["agent-ghost"] },
  } as Record<string, unknown>,
  stepSettings: { settings: { model: "gpt-5.1", deep: true }, sources: null },
  providers: { sunra: true, higgsfield: false, accounts: [] },
  credits: { sunra: { available: 12, quota: null }, higgsfield: { available: 3, quota: 10 }, accounts: null },
  catalog: {
    models: [
      mediaModel("m1", "sunra", ["1:1", "21:9"]),
      mediaModel("m2", "codebot", ["1:1"]),
      mediaModel("m3", "higgsfield", ["21:9"]),
    ],
  },
  price: { credits: 3 },
  secret: { secret: "whsec_test" },
  folders: {
    revision: 1,
    folders: [
      { id: "f1", name: "One" },
      { id: "f2", name: "Two" },
      { id: "f3", name: "Empty" },
    ],
    placement: { "wf-plain": "f1", "wf-none": "f2" },
  },
  foldersAfter: {
    revision: 2,
    folders: [
      { id: "f1", name: "One" },
      { id: "f2", name: "Two" },
    ],
    placement: { "wf-plain": "f1", "wf-chat": "f1", "wf-none": "f2" },
  },
};

const ok = <A>(value: A) => Effect.succeed(value);
const fail = (cause: unknown) => Effect.fail({ cause });
const missing = (key: string) => fail(new WorkflowStoreError({ code: "missing", message: sourceText(key as never) }));
const workflows = {
  listWithGraphs: () => ok(WORLD.list),
  list: () => ok(WORLD.list.map((item) => item.summary)),
  get: (id: string) => (id in WORLD.details ? ok(WORLD.details[id]) : missing("error.workflow.missing")),
  create: () => ok(WORLD.created),
  rename: () => ok(WORLD.renamed),
  setPaused: () => ok(WORLD.paused),
  remove: (id: string) => (id === "wf-boom" ? fail(new Error("disk on fire")) : ok(undefined)),
  saveGraph: (input: { baseRevision: number }) =>
    ok(
      input.baseRevision === 7
        ? { ok: false, conflict: WORLD.details["wf-none"] }
        : { ok: true, revision: input.baseRevision + 1 },
    ),
  versions: () => ok(WORLD.versions),
  versionGraph: (input: { versionId: string }) =>
    input.versionId === "v-missing"
      ? missing("error.workflow.versionMissing")
      : ok(input.versionId === "v-none" ? GRAPHS.none : GRAPHS.plain),
  restoreVersion: (input: { workflowId: string }) => ok(WORLD.details[input.workflowId]),
  startRun: () => ok(WORLD.started),
  runStep: () => ok(WORLD.step),
  stopStep: () => ok(undefined),
  stopRun: () => ok(undefined),
  retryStep: () => ok(WORLD.step),
  decide: () => ok(undefined),
  runs: () => ok(WORLD.page),
  run: () => ok(WORLD.run),
  stepSettings: () => ok(WORLD.stepSettings),
  workflowOf: (ref: { runId?: string; stepId?: string }) => ok(WORLD.scopes[ref.runId ?? ref.stepId ?? ""] ?? null),
  githubHistory: unused,
  githubLastEvent: unused,
  keepPicture: (draftId: string) => ok(`file-${draftId}`),
  mediaProviders: () => WORLD.providers,
  mediaCredits: () => ok(WORLD.credits),
  mediaCatalog: () => ok(WORLD.catalog),
  mediaPrice: () => ok(WORLD.price),
  rotateWorkflowSecret: () => ok(WORLD.secret),
};
const workflowFolders = {
  read: () => ok(WORLD.folders),
  change: (action: { type: string; folderId?: string }) =>
    action.type === "delete" && action.folderId === "gone"
      ? fail(new WorkflowFolderChangeRefused("unknown-folder"))
      : ok(WORLD.foldersAfter),
};

const obc = process.env.OBC;
if (!obc) throw new Error("Set OBC (source $OBC/tools/env.sh): the data goes under $OBC/data/srv2/.");
mkdirSync(join(obc, "data", "srv2"), { recursive: true });
const root = mkdtempSync(join(obc, "data", "srv2", "record-team-api-workflows-"));
const userData = join(root, "user-data");
const database = new CodeBotDatabase(userData);
const agentStore = new AgentStore(userData, join(root, "home"), database);
const mailbox = new MailboxStore(userData, agentStore.sharedRoot, agentStore.database);
const sidebar = new SidebarLayoutStore(join(userData, "sidebar-layout.json"));
const team = new TeamStore(join(userData, "codebot-team-server-v2.json"));
await runCauseEffect(sidebar.initialize());
await runCauseEffect(agentStore.initialize());
await runCauseEffect(mailbox.initialize());
await runCauseEffect(team.initialize());
await runCauseEffect(team.configure("Test Server", OWNER.username, OWNER.password));
const invite = await runCauseEffect(team.createInvite("member"));
const serverId = team.getIdentity()?.serverId;
if (!serverId) throw new Error("The team has no server id.");
writeFileSync(join(userData, AGENT_ACCESS_FILE), JSON.stringify({ version: 1, servers: { [serverId]: WORLD.access } }));
const agentAccess = new AgentAccessStore(join(userData, AGENT_ACCESS_FILE));
await runCauseEffect(agentAccess.load());
const realAgents = new AgentService({
  store: agentStore,
  mailbox,
  browser: agentBrowser as never,
  sidebarLayout: sidebar,
});
const agents = new Proxy(realAgents, {
  get: (target, key) => {
    if (key === "listAgents") return () => WORLD.agents;
    const value = Reflect.get(target, key);
    return typeof value === "function" ? value.bind(target) : value;
  },
});
const server = new TeamApiServer({
  store: team,
  agents: agents as never,
  mailbox,
  browser: teamBrowser as never,
  sidebarLayout: sidebar,
  appVersion: APP_VERSION,
  workflows: workflows as never,
  workflowFolders: workflowFolders as never,
  agentAccess,
});
const port = await Effect.runPromise(server.start());

interface Entry {
  name: string;
  method: string;
  target: string;
  headers: Record<string, string>;
  body?: string;
}

const V9 = { "CodeBot-Protocol-Version": "9", "CodeBot-App-Version": APP_VERSION };
const CAPS = [
  "workflows-v1",
  "workflow-folders-v1",
  "workflows-media-v1",
  "workflows-sunra-v1",
  "workflows-higgsfield-v1",
  "workflows-media-catalog-v1",
  "workflows-media-catalog-v2",
  "workflows-media-service-account-v1",
  "workflows-step-settings-v1",
  "workflows-pause-v1",
  "workflows-portable-v1",
  "workflows-github-v1",
  "reasoning-efforts-v1",
  "installed-skills",
].join(",");
const OWNER_AUTH = { ...V9, Authorization: "Bearer <token>", "CodeBot-Capabilities": CAPS };
const MEMBER_AUTH = { ...V9, Authorization: "Bearer <memberToken>", "CodeBot-Capabilities": CAPS };
const OWNER_NO_CAPS = { ...V9, Authorization: "Bearer <token>" };
const OWNER_BASE = { ...V9, Authorization: "Bearer <token>", "CodeBot-Capabilities": "workflows-v1" };
const post = (name: string, target: string, body: unknown, headers: Record<string, string> = OWNER_AUTH): Entry => ({
  name,
  method: "POST",
  target,
  headers,
  body: typeof body === "string" ? body : JSON.stringify(body),
});
const member = (name: string, target: string, body: unknown) => post(name, target, body, MEMBER_AUTH);
const W = "/v1/workflows";
const F = "/v1/workflow-folders";
const entries: Entry[] = [
  post("sign in", "/v1/auth/login", OWNER, V9),
  post("join", "/v1/join", { inviteToken: "<invite>", username: "member.one", password: "member password 1" }, V9),
  post("list without the capability", `${W}/list`, {}, OWNER_NO_CAPS),
  { name: "GET of the list route", method: "GET", target: `${W}/list`, headers: OWNER_AUTH },
  post("list with bad JSON", `${W}/list`, "{not json"),
  post("list", `${W}/list`, {}),
  member("list as a member", `${W}/list`, {}),
  post("get", `${W}/get`, { workflowId: "wf-plain" }),
  member("get as a member", `${W}/get`, { workflowId: "wf-plain" }),
  post("get without an id", `${W}/get`, {}),
  post("get a missing workflow", `${W}/get`, { workflowId: "wf-missing" }),
  member("get a blocked agent's workflow", `${W}/get`, { workflowId: "wf-none" }),
  member("get an unlisted agent's workflow", `${W}/get`, { workflowId: "wf-ghost" }),
  post("get an unlisted agent's workflow as the owner", `${W}/get`, { workflowId: "wf-ghost" }),
  post("get a newer workflow", `${W}/get`, { workflowId: "wf-newer" }),
  post("create without a title", `${W}/create`, { graph: GRAPHS.plain }),
  member("create an admin graph as a member", `${W}/create`, { title: "A", graph: GRAPHS.admin }),
  post("create an admin graph", `${W}/create`, { title: "A", graph: GRAPHS.admin }),
  member("create with a view agent", `${W}/create`, { title: "A", graph: GRAPHS.view }),
  member("create without a graph", `${W}/create`, { title: "A" }),
  member("rename a chat workflow", `${W}/rename`, { workflowId: "wf-chat", title: "B" }),
  member("rename", `${W}/rename`, { workflowId: "wf-plain", title: "Renamed" }),
  post("rename without a title", `${W}/rename`, { workflowId: "wf-plain" }),
  post("delete a failing workflow", `${W}/delete`, { workflowId: "wf-boom" }),
  post("delete", `${W}/delete`, { workflowId: "wf-plain" }),
  member("save a channel output as a member", `${W}/save-graph`, {
    workflowId: "wf-plain",
    baseRevision: 1,
    graph: GRAPHS.place,
  }),
  post("save a channel output", `${W}/save-graph`, { workflowId: "wf-plain", baseRevision: 1, graph: GRAPHS.place }),
  post("save with a conflict", `${W}/save-graph`, { workflowId: "wf-plain", baseRevision: 7, graph: GRAPHS.plain }),
  member("save with a hidden conflict", `${W}/save-graph`, {
    workflowId: "wf-plain",
    baseRevision: 7,
    graph: GRAPHS.plain,
  }),
  post("save a bad graph", `${W}/save-graph`, { workflowId: "wf-plain", baseRevision: 1, graph: { nodes: 1 } }),
  post("versions", `${W}/versions`, { workflowId: "wf-plain" }),
  member("version graph of a hidden agent", `${W}/version-graph`, { workflowId: "wf-plain", versionId: "v-none" }),
  post("version graph", `${W}/version-graph`, { workflowId: "wf-plain", versionId: "v1" }),
  post("version graph of a missing version", `${W}/version-graph`, { workflowId: "wf-plain", versionId: "v-missing" }),
  member("restore a hidden agent's version", `${W}/restore-version`, { workflowId: "wf-plain", versionId: "v-none" }),
  post("restore a version", `${W}/restore-version`, { workflowId: "wf-plain", versionId: "v1" }),
  member("start a view agent's run", `${W}/start-run`, { workflowId: "wf-view", requestId: "r1" }),
  member("start a run", `${W}/start-run`, { workflowId: "wf-chat", requestId: "r1" }),
  post("start a run without a request id", `${W}/start-run`, { workflowId: "wf-chat" }),
  member("run a step", `${W}/run-step`, { workflowId: "wf-chat", nodeId: "a", requestId: "r2" }),
  member("stop a blocked agent's step", `${W}/stop-step`, { stepId: "step-none" }),
  member("stop an unlisted agent's step", `${W}/stop-step`, { stepId: "step-ghost" }),
  member("stop an unknown step", `${W}/stop-step`, { stepId: "step-unknown" }),
  member("stop a step", `${W}/stop-step`, { stepId: "step-chat" }),
  member("stop a view agent's run", `${W}/stop-run`, { runId: "run-view" }),
  member("stop a run", `${W}/stop-run`, { runId: "run-plain" }),
  member("retry a step", `${W}/retry-step`, { stepId: "step-chat", requestId: "r3" }),
  member("decide", `${W}/decide`, { stepId: "step-chat", approved: true }),
  post("decide without approved", `${W}/decide`, { stepId: "step-chat" }),
  member("runs", `${W}/runs`, { workflowId: "wf-plain", limit: 10 }),
  post("run", `${W}/run`, { runId: "run-chat" }),
  post("an unknown run", `${W}/run`, { runId: "run-unknown" }),
  member("rotate a secret as a member", `${W}/rotate-webhook-secret`, { workflowId: "wf-plain", nodeId: "t" }),
  post("rotate a secret", `${W}/rotate-webhook-secret`, { workflowId: "wf-plain", nodeId: "t" }),
  post("keep a picture without the media capability", `${W}/media/keep-picture`, { draftId: "d1" }, OWNER_BASE),
  post("keep a picture", `${W}/media/keep-picture`, { draftId: "d1" }),
  post("sunra providers", `${W}/media/providers`, {}),
  post("sunra credits", `${W}/media/credits`, {}),
  post("higgsfield providers", `${W}/media/higgsfield/providers`, {}),
  post("higgsfield credits", `${W}/media/higgsfield/credits`, {}),
  post("service accounts", `${W}/media/service-accounts`, {}),
  post("service credits", `${W}/media/service-credits`, {}),
  member("pause", `${W}/pause`, { workflowId: "wf-plain", paused: true }),
  member("pause a chat workflow", `${W}/pause`, { workflowId: "wf-chat", paused: true }),
  post("export without files", `${W}/export`, { workflowId: "wf-plain" }),
  post("step settings", `${W}/step-settings`, { stepId: "step-plain" }),
  member("step settings of an unlisted agent", `${W}/step-settings`, { stepId: "step-ghost" }),
  post("step settings of an unknown step", `${W}/step-settings`, { stepId: "step-unknown" }),
  post("media catalog", `${W}/media/catalog`, {}),
  post("media catalog v2", `${W}/media/v2/catalog`, {}),
  post("media price without a model", `${W}/media/price`, {}),
  post("media price", `${W}/media/v2/price`, {
    model: "m1",
    kind: "image",
    aspect: "1:1",
    duration: 0,
    resolution: null,
    transparent: false,
  }),
  post("github catalog without github", `${W}/github/catalog`, {}),
  post("folders without the capability", F, {}, OWNER_BASE),
  post("folders", F, {}),
  member("folders as a member", F, {}),
  member("place a blocked agent's workflow", `${F}/actions`, {
    type: "place",
    workflowIds: ["wf-none"],
    folderId: "f1",
  }),
  member("place a chat workflow", `${F}/actions`, { type: "place", workflowIds: ["wf-chat"], folderId: "f1" }),
  member("place a workflow", `${F}/actions`, { type: "place", workflowIds: ["wf-plain"], folderId: "f1" }),
  member("rename a folder with a blocked workflow", `${F}/actions`, { type: "rename", folderId: "f2", name: "X" }),
  post("delete a gone folder", `${F}/actions`, { type: "delete", folderId: "gone" }),
  post("a bad folder action", `${F}/actions`, { type: "explode" }),
];

const values = new Map<string, string>([["<invite>", invite.token]]);
const fill = (text: string) => [...values].reduce((out, [name, value]) => out.split(name).join(value), text);

function send(entry: Entry): Promise<{ status: number; headers: Record<string, string>; body: string }> {
  const headers = Object.fromEntries(Object.entries(entry.headers).map(([key, value]) => [key, fill(value)]));
  const body = entry.body === undefined ? undefined : fill(entry.body);
  return new Promise((resolve, reject) => {
    const request = httpRequest(
      {
        host: "127.0.0.1",
        port,
        method: entry.method,
        path: fill(entry.target),
        headers: { ...headers, ...(body === undefined ? {} : { "Content-Type": "application/json" }) },
      },
      (response) => {
        const chunks: Buffer[] = [];
        response.on("data", (chunk: Buffer) => chunks.push(chunk));
        response.on("end", () => {
          const kept: Record<string, string> = {};
          for (const name of ["content-type", "cache-control", "x-content-type-options"]) {
            const value = response.headers[name];
            if (typeof value === "string") kept[name] = value;
          }
          resolve({ status: response.statusCode ?? 0, headers: kept, body: Buffer.concat(chunks).toString("utf8") });
        });
      },
    );
    request.on("error", reject);
    if (body !== undefined) request.write(body);
    request.end();
  });
}

function normalize(text: string): string {
  return [...values]
    .reduce((out, [name, value]) => out.split(value).join(name), text)
    .replace(/[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}/g, "<uuid>")
    .replace(/"sessionToken":"[A-Za-z0-9_-]+"/g, '"sessionToken":"<session>"');
}

const recorded = [];
for (const entry of entries) {
  const answer = await send(entry);
  if (entry.name === "sign in") values.set("<token>", JSON.parse(answer.body).sessionToken);
  if (entry.name === "join") values.set("<memberToken>", JSON.parse(answer.body).sessionToken);
  recorded.push({
    ...entry,
    status: answer.status,
    responseHeaders: answer.headers,
    responseBody: normalize(answer.body),
  });
  process.stderr.write(`${entry.name}: ${answer.status}\n`);
}

await Effect.runPromise(server.stop());
await runCauseEffect(realAgents.stop());
database.close();
writeFileSync(
  join(import.meta.dirname, "../tests/fixtures/team-api-workflows.json"),
  `${JSON.stringify({ appVersion: APP_VERSION, owner: OWNER, world: WORLD, entries: recorded }, null, 1)}\n`,
);
rmSync(root, { recursive: true, force: true });
process.exit(0);
