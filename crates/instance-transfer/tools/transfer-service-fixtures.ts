// biome-ignore-all lint: a recording tool for the Rust tests; it feeds the TS service fakes (`as never`, open records).
// biome-ignore-all plugin: same.
// Records the TS `InstanceTransferService` over a seeded fake app (TRANSFER-2): an export with chat history, channels
// (members, memories, routines with runs, messages with files), webhook routines and shared skills, and the apply of
// that file on a second fake app that logs every call. The Rust tests build the same fake app and compare.
// The seeded data folder is under `$OBC/data/transfer-2/` (never the real app data).
// Run from the repository with Node 22.5 or newer:
// node node_modules/.bin/tsx crates/instance-transfer/tools/transfer-service-fixtures.ts
import { mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { Effect } from "effect";
import { unzipSync, zipSync } from "fflate";
import { InstanceTransferService } from "../../../src/main/instance-transfer-service";

const out = join(import.meta.dirname, "../tests/fixtures");
const world = join(import.meta.dirname, "../../../../data/transfer-2/ts-world");
rmSync(world, { recursive: true, force: true });
mkdirSync(world, { recursive: true });

const text = (bytes: string) => new TextEncoder().encode(bytes);
const at = "2026-01-01T00:00:00.000Z";

// ---- the seeded data folder (the same files the Rust test writes)
const files: Record<string, string> = {
  "alpha/notes.txt": "alpha notes",
  "files/a1.txt": "first attachment",
  "files/c1.txt": "channel attachment",
  "files/chan.png": "png-bytes",
};
for (const [name, body] of Object.entries(files)) {
  mkdirSync(join(world, name, ".."), { recursive: true });
  writeFileSync(join(world, name), body);
}
const path = (name: string) => join(world, name);

const attachment = (id: string, name: string, size: number) => ({
  id,
  name,
  size,
  kind: "file",
  mimeType: "text/plain",
  previewKind: "none",
  previewUrl: null,
});
const message = (id: string, extra: Record<string, unknown> = {}) => ({
  id,
  text: `Text ${id}`,
  createdAt: at,
  author: "user",
  status: "completed",
  ...extra,
});

const agentSummaries = ["alpha", "beta"].map((id) => ({
  id,
  name: id === "alpha" ? "Alpha" : "Beta",
  title: "Helper",
  description: "Does things.",
  avatarSeed: `seed-${id}`,
  avatarHue: 30,
  avatarUrl: null,
  provider: "claude",
  model: "claude-sonnet",
  reasoningEffort: "high",
  notifications: true,
  workspacePath: path(id),
}));
mkdirSync(path("beta"), { recursive: true });

const routine = (id: string, schedule: Record<string, unknown>, extra = {}) => ({
  id,
  name: `Routine ${id}`,
  instruction: "Check.",
  active: true,
  timezone: "Europe/Berlin",
  trigger: { kind: "schedule", schedule },
  createdAt: at,
  updatedAt: at,
  ...extra,
});
const runFields = (id: string, routineId: string) => ({
  id,
  routineId,
  triggerId: null,
  kind: "scheduled",
  scheduledFor: at,
  routineName: `Routine ${routineId}`,
  instruction: "Check.",
  status: "succeeded",
  error: null,
  createdAt: at,
  updatedAt: at,
});

const history: Record<string, unknown[]> = {
  alpha: [
    {
      main: true,
      title: "",
      titleSource: "auto",
      origin: "user",
      archived: false,
      routineId: null,
      preview: "Hi there",
      messages: [
        message("hm1", {
          senderAgentId: "beta",
          delivery: { status: "completed" },
          reaction: null,
          reactions: [],
        }),
        message("hm2", {
          author: "assistant",
          senderAgentId: "alpha",
          attachments: [attachment("att1", "a1.txt", 16), attachment("att2", "gone.txt", 5)],
        }),
      ],
    },
    {
      main: false,
      title: "Side chat",
      titleSource: "user",
      origin: "agent",
      archived: true,
      routineId: "r1",
      messages: [
        message("hm3", {
          itemType: "routine-run-event:succeeded:r1:run1",
          author: "system",
          source: "system",
          routine: { routineId: "r1", runId: "run1", name: "Routine r1", scheduledFor: at },
        }),
      ],
    },
  ],
  beta: [],
};
const resolveFile = (id: string) =>
  id === "att1"
    ? { path: path("files/a1.txt"), mimeType: "text/plain", name: "a1.txt" }
    : id === "catt1"
      ? { path: path("files/c1.txt"), mimeType: "text/plain", name: "c1.txt" }
      : null;

const longText = "x".repeat(2100);
const channels: Record<string, any> = {
  "chan-one": {
    id: "chan-one",
    name: "General",
    title: "Talk",
    instructions: longText,
    members: [{ agentId: "alpha" }, { agentId: "beta" }, { agentId: "gamma" }],
    leadAgentId: "alpha",
    isolated: true,
    browser: { kind: "member", agentId: "beta" },
    icon: { name: "megaphone", hue: 120 },
    archived: false,
  },
  "chan-two": {
    id: "chan-two",
    name: "Others",
    title: "",
    instructions: "",
    members: [{ agentId: "gamma" }],
    leadAgentId: null,
    archived: false,
  },
  "Bad Id!": {
    id: "Bad Id!",
    name: "Odd",
    title: "",
    instructions: "short",
    members: [{ agentId: "beta" }],
    leadAgentId: null,
    browser: { kind: "member", agentId: "gamma" },
    archived: true,
  },
};
const channelMessages: Record<string, unknown[]> = {
  "chan-one": [
    {
      id: "cm1",
      channelId: "chan-one",
      sequence: 1,
      author: { kind: "member", id: "owner-1", name: "Olive" },
      taskId: "t1",
      superseded: false,
      message: message("cm1"),
    },
    {
      id: "cm2",
      channelId: "chan-one",
      sequence: 2,
      author: { kind: "agent", id: "alpha", name: "Alpha" },
      taskId: null,
      superseded: false,
      message: message("cm2", {
        author: "assistant",
        senderAgentId: "alpha",
        replyToMessageId: "cm1",
        attachments: [attachment("catt1", "c1.txt", 18)],
        reactions: [],
      }),
    },
    {
      id: "cm3",
      channelId: "chan-one",
      sequence: 3,
      author: { kind: "agent", id: "gamma", name: "Gamma" },
      taskId: null,
      superseded: false,
      message: message("cm3"),
    },
    {
      id: "cm4",
      channelId: "chan-one",
      sequence: 4,
      author: { kind: "member", id: "other-member", name: "Other" },
      taskId: null,
      superseded: true,
      message: message("cm4"),
    },
    {
      id: "cm5",
      channelId: "chan-one",
      sequence: 5,
      author: { kind: "coordinator", id: "coordinator", name: "Coordinator" },
      taskId: null,
      superseded: false,
      message: message("cm5", {
        author: "system",
        status: "streaming",
        itemType: "routine-run-event:succeeded:cr1:crun1",
        routine: { routineId: "cr1", runId: "crun1", name: "Routine cr1", scheduledFor: at },
      }),
    },
  ],
  "Bad Id!": [],
};

const webhook = (id: string, name: string, trigger: Record<string, unknown>, extra = {}) => ({
  id,
  owner: { kind: "agent", id: "alpha" },
  name,
  instruction: "React.",
  active: true,
  timezone: "Europe/Berlin",
  trigger,
  createdAt: at,
  updatedAt: at,
  ...extra,
});
const webhooks: Record<string, unknown[]> = {
  "agent:alpha": [
    webhook(
      "wh1",
      "Push hook",
      {
        kind: "webhook",
        url: null,
        eventType: "push",
        filters: [{ pointer: "/ref", value: "main" }],
      },
      { limitPolicy: "skip", missedPolicy: "run-once", runIn: "thread" },
    ),
    webhook("wh2", "Timer", { kind: "schedule", schedule: { kind: "daily", time: "08:00" } }),
  ],
  "agent:beta": [
    webhook("wh3", "Broken", { kind: "webhook", url: null, eventType: null, filters: [] }),
    webhook("wh4", "Any hook", { kind: "webhook", url: null, eventType: null, filters: [] }, { active: false }),
  ],
  "channel:chan-one": [
    webhook(
      "wh5",
      "Channel hook",
      {
        kind: "webhook",
        url: null,
        eventType: "issue",
        filters: [{ pointer: "", value: 1 }],
      },
      { runIn: "chat" },
    ),
  ],
};

const skillZip = (files: Record<string, string>, wrapper = "") =>
  zipSync(Object.fromEntries(Object.entries(files).map(([name, body]) => [wrapper + name, text(body)])));
const skillSource: Record<string, Uint8Array> = {
  s1: skillZip({ "SKILL.md": "---\nname: Alpha\ndescription: a\n---\nbody" }),
  s2: skillZip({ "SKILL.md": "---\nname: Free\ndescription: b\n---\nfree", "scripts/run.sh": "echo hi" }),
  s4: skillZip({ "SKILL.md": "---\nname: Wrapped\ndescription: c\n---\nwrap" }, "wrapped-skill/"),
};

const shared = {
  list: () =>
    Effect.succeed({
      skills: [
        { id: "s1", slug: "alpha", name: "Alpha", version: 2 },
        { id: "s2", slug: "free", name: "Free", version: 1 },
        { id: "s4", slug: "wrapped", name: "Wrapped", version: 3 },
      ],
      unreadable: ["s9"],
    }),
  assigned: (_ids: readonly string[]) => Effect.succeed(new Set(["s1"])),
  bundle: (id: string, _version: number) => Effect.succeed(skillSource[id] as Uint8Array),
  add: () => Effect.void,
};

const exporterActor = { id: "owner-1", name: "Olive" };

const routinesByAgent: Record<string, unknown[]> = {
  alpha: [
    routine("r1", { kind: "daily", time: "09:30" }, { runIn: "chat", limitPolicy: "wait" }),
    routine("r2", { kind: "once", date: "2026-03-01", time: "10:00" }),
  ],
  beta: [],
};
const runsByRoutine: Record<string, unknown[]> = {
  r1: [runFields("run1", "r1")],
  cr1: [runFields("crun1", "cr1")],
};
const channelMemories: Record<string, unknown[]> = { "chan-one": [{ id: "cmem1", text: "Be kind." }] };
const channelRoutines: Record<string, unknown[]> = {
  "chan-one": [routine("cr1", { kind: "daily", time: "11:00" }, { runIn: "thread" })],
};
const channelImages: Record<string, unknown> = {
  "chan-one": { path: "files/chan.png", mimeType: "image/png" },
};
const fileInfo: Record<string, unknown> = {
  att1: { path: "files/a1.txt", mimeType: "text/plain", name: "a1.txt" },
  catt1: { path: "files/c1.txt", mimeType: "text/plain", name: "c1.txt" },
};
const skillList = [
  { id: "s1", slug: "alpha", name: "Alpha", version: 2 },
  { id: "s2", slug: "free", name: "Free", version: 1 },
  { id: "s4", slug: "wrapped", name: "Wrapped", version: 3 },
];
// What the Rust fake app serves: the same data, with the paths in the data folder as relative names.
const sidebar = {
  agentOrder: ["alpha", "beta"],
  agentAssignments: { alpha: "sec1" },
  sections: [{ id: "sec1", name: "Team" }],
};
const seed = {
  sidebar,
  files,
  agents: agentSummaries.map(({ workspacePath: _workspace, ...rest }) => rest),
  routines: routinesByAgent,
  runs: runsByRoutine,
  history,
  fileInfo,
  channels,
  channelMessages,
  channelMemories,
  channelRoutines,
  channelImages,
  webhooks,
  skills: {
    list: skillList,
    unreadable: ["s9"],
    assigned: ["s1"],
    bundles: Object.fromEntries(
      Object.entries(skillSource).map(([id, bytes]) => [id, Buffer.from(bytes).toString("base64")]),
    ),
  },
};

function exportApp(options: { failSkills?: boolean } = {}) {
  const agents = {
    listAgents: () => agentSummaries,
    resolveAvatar: () => null,
    listRoutines: (id: string) => routinesByAgent[id] ?? [],
    listRoutineRuns: (input: { routineId: string }) => runsByRoutine[input.routineId] ?? [],
    getMemorySelection: () => ({ selections: [] }),
    listMemories: () => [],
    readTransferHistory: (id: string) => history[id] ?? [],
    resolveTransferFile: (id: string) => Effect.succeed(resolveFile(id)),
    channels: {
      store: {
        ids: () => Object.keys(channels),
        get: (id: string) => channels[id],
        messages: (id: string) => channelMessages[id] ?? [],
      },
      images: {
        resolve: (channel: { id: string }) =>
          channel.id === "chan-one" ? { path: path("files/chan.png"), mimeType: "image/png" } : null,
      },
    },
    listChannelMemories: (id: string) => channelMemories[id] ?? [],
    listChannelRoutines: (id: string) => channelRoutines[id] ?? [],
    listChannelRoutineRuns: (input: { routineId: string }) => runsByRoutine[input.routineId] ?? [],
  };
  const settings = {
    signedInProviders: () => ["claude"],
    mcpServers: () => [],
    customProviders: () => [],
    customAgents: () => Effect.succeed([]),
    providersOff: () => [],
    sidebar: () => sidebar,
    routineFlowLinks: () => Effect.succeed([]),
  };
  return new InstanceTransferService({
    agents,
    skills: {},
    serverIdentity: { read: () => ({ name: "Server one", logo: null }), save: () => Effect.void },
    settings,
    sharedRoot: path("shared"),
    channelActor: () => exporterActor,
    webhookRoutines: {
      list: (owner: { kind: string; id: string }) => Effect.succeed(webhooks[`${owner.kind}:${owner.id}`] ?? []),
      save: () => Effect.die("unused"),
    },
    sharedSkills: options.failSkills ? { ...shared, bundle: () => Effect.fail(new Error("no bundle")) } : shared,
    appVersion: "1.2.3",
    now: () => new Date("2026-02-03T04:05:06.000Z"),
    timezone: () => "Europe/Berlin",
  } as never);
}

const makeNormalizer = () => {
  const ids = new Map<string, string>();
  const uuid = /[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}/gu;
  const visit = (value: unknown): unknown => {
    if (typeof value === "string") {
      const swapped = value.replace(uuid, (found) => {
        if (!ids.has(found)) ids.set(found, `<uuid-${ids.size + 1}>`);
        return ids.get(found) as string;
      });
      return /^\/.*\/\d+$/u.test(swapped) ? swapped.replace(/^.*\/(\d+)$/u, "<scratch>/$1") : swapped;
    }
    if (Array.isArray(value)) return value.map(visit);
    if (value instanceof Map) return visit(Object.fromEntries(value));
    if (value && typeof value === "object")
      return Object.fromEntries(Object.entries(value).map(([key, item]) => [key, visit(item)]));
    return value;
  };
  return visit;
};

const run = <A>(effect: Effect.Effect<A, unknown>) => Effect.runPromise(effect as Effect.Effect<A, never>);
const base64 = (bytes: Uint8Array) => Buffer.from(bytes).toString("base64");

async function recordExport(name: string, input: Record<string, unknown>, options = {}) {
  const target = join(world, `${name}.zip`);
  const result = await run(exportApp(options).exportTo(target, input as never));
  const bytes = new Uint8Array(readFileSync(target));
  const unzipped = unzipSync(bytes);
  const entries = Object.entries(unzipped).map(([entry, data]) => ({ name: entry, data: base64(data) }));
  const manifest = JSON.parse(new TextDecoder().decode(unzipped["codebot-transfer.json"]));
  return { name, input, result, zip: base64(bytes), entries, manifest };
}

// ---- the app that imports: every call that matters is logged
function importApp(name: string, options: { failSkillsList?: boolean; failHook?: string } = {}) {
  const log: unknown[] = [];
  const normalize = makeNormalizer();
  const note = (call: string, args: unknown) => log.push({ call, args: normalize(args) });
  const dir = join(world, `import-${name}`);
  mkdirSync(dir, { recursive: true });
  let count = 0;
  const next = (prefix: string) => `${prefix}${++count}`;
  const agent = (input: Record<string, unknown>) => {
    const id = next("new-");
    const workspacePath = join(dir, id);
    mkdirSync(workspacePath, { recursive: true });
    return { ...input, id, workspacePath, notifications: true };
  };
  const created: Record<string, any> = {};
  const store = {
    get: (id: string) => ({ id }),
    messages: (_id: string, _before?: number, limit?: number) => (limit ? [{ sequence: 7 }] : []),
    update: (channel: { id: string }, changes: { messages: unknown[] }) => {
      note("store.update", { channelId: channel.id, messages: changes.messages });
      return channel;
    },
    context: (channelId: string, agentId: string) => ({ threadId: `thread-${channelId}-${agentId}` }),
  };
  const mailbox = {
    stageGeneratedCopy: (input: { sourcePath: string; name: string; mimeType: string }) => {
      note("mailbox.stageGeneratedCopy", { ...input, content: readFileSync(input.sourcePath, "utf8") });
      return Effect.succeed(attachment(next("copy-"), input.name, 1));
    },
    persistGeneratedAttachmentsWith: (staged: string[], event: string, write: () => void) => {
      note("mailbox.persist", { staged, event });
      write();
    },
    discardStagedGeneratedAttachments: () => Effect.void,
  };
  const agents = {
    listAgents: () => [],
    listModels: () => [{ provider: "claude", id: "claude-sonnet" }],
    createAgentProfile: (input: Record<string, unknown>) => {
      const made = agent(input);
      created[made.id] = made;
      return Effect.succeed(made);
    },
    updateAgent: (input: { agentId: string }) => Effect.succeed(created[input.agentId]),
    setAvatar: (id: string) => Effect.succeed(created[id]),
    deleteAgent: () => Effect.void,
    createRoutine: (input: Record<string, unknown>) => {
      note("createRoutine", input);
      return { id: next("nr") };
    },
    importRoutineRuns: (agentId: string, routineId: string, runs: { id: string }[]) => {
      note("importRoutineRuns", { agentId, routineId, runs });
      return runs.map(() => next("nrun"));
    },
    memoryLimit: () => 10,
    createMemory: () => ({ id: next("mem") }),
    initializeMemorySelection: () => undefined,
    getMemorySelection: () => ({ selections: [] }),
    setMemoryInclusion: () => undefined,
    readTransferHistory: () => [],
    resolveTransferFile: () => Effect.succeed(null),
    importTransferHistory: (input: any, readerId: string) => {
      const files = Object.fromEntries(
        [...input.files].map(([id, file]: [string, { path: string }]) => [
          id,
          { ...file, content: readFileSync(file.path, "utf8") },
        ]),
      );
      note("importTransferHistory", { ...input, files, readerId });
      return Effect.succeed(undefined);
    },
    channels: {
      store,
      mailbox,
      command: (command: { type: string; channelId: string }, actor: unknown) => {
        note("channels.command", { command, actor });
        return Effect.succeed({ id: command.channelId });
      },
      setImage: (id: string, image: { mimeType: string; bytes: Uint8Array }) => {
        note("channels.setImage", { id, mimeType: image?.mimeType });
        return Effect.succeed(undefined);
      },
    },
    createChannelMemory: (input: unknown) => note("createChannelMemory", input),
    createChannelRoutine: (input: unknown) => {
      note("createChannelRoutine", input);
      return { id: next("ncr") };
    },
    importChannelRoutineRuns: (channelId: string, routineId: string, runs: { id: string }[]) => {
      note("importChannelRoutineRuns", { channelId, routineId, runs });
      return runs.map(() => next("ncrun"));
    },
    deleteChannel: (id: string) => {
      note("deleteChannel", id);
      return Effect.void;
    },
  };
  const settings = {
    signedInProviders: () => ["claude"],
    mcpServers: () => [],
    customProviders: () => [],
    customAgents: () => Effect.succeed([]),
    providersOff: () => [],
    sidebar: () => ({ agentOrder: [], agentAssignments: {}, sections: [] }),
    routineFlowLinks: () => Effect.succeed([]),
    mutateSidebar: (action: { type: string; name?: string }) => {
      note("mutateSidebar", action);
      return Effect.succeed({ agentOrder: [], agentAssignments: {}, sections: [{ id: "new-sec", name: "Team" }] });
    },
    connectRoutineFlow: () => Effect.void,
    saveMcpServer: () => Effect.void,
    saveCustomProvider: () => Effect.void,
  };
  const sharedSkills = {
    list: () =>
      options.failSkillsList
        ? Effect.fail(new Error("no library"))
        : Effect.succeed({
            skills: [{ id: "x1", slug: "free", name: "Free", version: 1 }],
            unreadable: [],
          }),
    bundle: () => Effect.succeed(skillZip({ "SKILL.md": "---\nname: Free\ndescription: other\n---\nchanged" })),
    add: (bytes: Uint8Array) => {
      const files = unzipSync(bytes);
      note(
        "sharedSkills.add",
        Object.fromEntries(Object.entries(files).map(([file, data]) => [file, new TextDecoder().decode(data)])),
      );
      return Effect.void;
    },
  };
  const service = new InstanceTransferService({
    agents,
    skills: { library: () => ({ list: () => Effect.succeed([]) }), installLocal: () => Effect.void },
    settings,
    sharedRoot: join(dir, "shared"),
    serverIdentity: {
      read: () => null,
      save: (input: unknown) => {
        note("serverIdentity.save", input);
        return Effect.void;
      },
    },
    channelActor: () => ({ id: "importer-1", name: "Imogen" }),
    webhookRoutines: {
      list: () => Effect.succeed([]),
      save: (input: { name: string }) => {
        note("webhooks.save", input);
        return input.name === options.failHook
          ? Effect.fail(new Error("The routine was refused."))
          : Effect.succeed({ routine: { id: next("nwh") } });
      },
    },
    sharedSkills,
    appVersion: "9.9.9",
    timezone: () => "Europe/Berlin",
  } as never);
  return { service, log, normalize };
}

async function recordApply(
  name: string,
  zipPath: string,
  input: Record<string, unknown>,
  options: { failSkillsList?: boolean; failHook?: string } = {},
) {
  const { service, log, normalize } = importApp(name, options);
  const preview = (await run(service.stage(zipPath))) as { token: string; warnings: string[] };
  const result = await run(service.apply({ ...input, token: preview.token } as never, "local", "Europe/Berlin"));
  const agentsOut = (result as { agents: Record<string, unknown>[] }).agents.map(
    ({ workspacePath: _workspace, ...rest }) => rest,
  );
  return {
    name,
    input,
    options,
    preview: { warnings: preview.warnings },
    result: normalize({ ...(result as object), agents: agentsOut }),
    log,
  };
}

const full = {
  agentIds: ["alpha", "beta"],
  includeFiles: false,
  includeSettings: true,
  includeHistory: true,
  includeChannelMessages: true,
  includeServerPreferences: true,
};
const exports = [
  await recordExport("full", full),
  await recordExport("no-messages", { ...full, includeChannelMessages: false }),
  await recordExport("history-only", { ...full, includeSettings: false, includeChannelMessages: undefined }),
  await recordExport("skills-fail", full, { failSkills: true }),
];
const applyInput = {
  keys: ["alpha", "beta"],
  includeSettings: true,
  includeFiles: false,
  includeServerPreferences: true,
};
const applies = [
  await recordApply("full", join(world, "full.zip"), applyInput, { failHook: "Broken" }),
  await recordApply("no-library", join(world, "full.zip"), applyInput, { failSkillsList: true }),
  await recordApply("history-only", join(world, "history-only.zip"), { ...applyInput, includeSettings: false }),
];
writeFileSync(join(out, "transfer-service.json"), `${JSON.stringify({ seed, exports, applies }, null, 2)}\n`);
console.log("wrote transfer-service.json");
