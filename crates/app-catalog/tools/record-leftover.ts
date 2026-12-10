// biome-ignore-all lint: fixture recorder, run by hand with bun.
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { Effect } from "effect";
import {
  canAdministerServer,
  decodeLeftoverOverview,
  parseAddLeftoverJob,
  parseLeftoverJobInput,
  parseLeftoverSettings,
} from "../../../packages/contracts/src/ipc";
import { errorReference } from "../../../packages/user-errors/src/reference";
import { personAccounts, setPersonAccountsSource } from "../../../src/backend/agent/person-accounts";
import { runCauseEffect } from "../../../src/backend/effect-boundary";
import { createLeftoverHost } from "../../../src/main/leftover-limits/leftover-host";

const NOW_MS = 1_700_000_000_000;
const NOW = NOW_MS / 1000;
Date.now = () => NOW_MS;

const window = (usedPercent: number, windowDurationMins: number | null, inSeconds: number | null) => ({
  usedPercent,
  windowDurationMins,
  resetsAt: inSeconds === null ? null : NOW + inSeconds,
});

const world = {
  nowMs: NOW_MS,
  configured: true,
  ownerMemberId: "m0",
  members: [
    { id: "m0", username: "boss", email: null, name: "  Boss  ", role: "owner", createdAt: "x", disabled: false },
    {
      id: "m1",
      username: "ann",
      email: "ann@example.test",
      name: "  ",
      role: "member",
      createdAt: "x",
      disabled: false,
    },
    { id: "m2", username: "bob", email: null, name: null, role: "admin", createdAt: "x", disabled: false },
    { id: "m3", username: "gone", email: null, name: "Gone", role: "member", createdAt: "x", disabled: true },
    { id: "m4", username: "own", email: null, name: "Co Owner", role: "owner", createdAt: "x", disabled: false },
  ],
  agentLevels: { "m1:a2": "chat", "m1:a1": "view", "m2:a1": "manage", "m2:a5": "chat" } as Record<string, string>,
  status: {
    providers: [
      {
        id: "codex",
        accounts: [
          { id: "default", label: "Main", models: [] },
          { id: "a00000000000000aa", label: "Ann codex", models: [] },
        ],
        accountPool: { enabled: true, leftOut: ["a00000000000000aa"] },
      },
      { id: "claude", accounts: [{ id: "a0123456789abcdef", label: "Ann claude" }] },
      { id: "grok" },
    ],
  },
  accountOwners: { a00000000000000aa: "m1", a0123456789abcdef: "m1" } as Record<string, string>,
  poolOn: { "m1:claude": true } as Record<string, boolean>,
  personRows: [
    { provider: "claude", id: "a0123456789abcdef", state: "connected" },
    { provider: "claude", id: "a0000000000000ccc", state: "connected" },
    { provider: "claude", id: "a0000000000000ddd", state: "failed" },
  ],
  agents: [
    { id: "a1", provider: "codex" },
    { id: "a2", provider: "claude", providerAccountId: "a0123456789abcdef" },
    { id: "a3", provider: "codex", pendingRuntime: { provider: "claude", providerAccountId: "a0123456789abcdef" } },
    { id: "a4", provider: "grok" },
    {
      id: "a5",
      provider: "codex",
      backupModels: { automatic: true, order: [{ provider: "codex", providerAccountId: "a00000000000000aa" }] },
    },
  ],
  signIns: {
    limits: [
      { id: "codex", primary: window(30.5, 300, 7200), secondary: window(20, 10080, 20 * 3600) },
      { id: "grok", readFailed: true, primary: window(1, 300, 60), secondary: null },
      { id: "claude", accountId: "a0000000000000eee", primary: window(1, 300, 60), secondary: null },
      { id: "cursor", primary: window(95, null, -5), secondary: null },
      { id: "kimi", primary: null, secondary: null },
    ],
  },
  extra: {
    limits: [
      {
        id: "claude",
        accountId: "a0123456789abcdef",
        primary: window(10, 300, 3600),
        secondary: window(5, 10080, 10 * 3600),
      },
      { id: "codex", accountId: "a00000000000000aa", primary: null, secondary: window(90, 10080, 3600) },
      { id: "claude", accountId: "a0000000000000001", primary: window(10, 300, 3600), secondary: null },
      { id: "codex", primary: window(1, 300, 60), secondary: null },
    ],
  },
  conversationSender: { id: "m0", name: "Boss" },
  tasks: {} as Record<string, { id: string; state: string }[]>,
};

const settings = (changes: Record<string, unknown>) => ({
  hidden: false,
  minLeftPercent: 50,
  resetWithinHours: 36,
  jobMode: "ask",
  floorPercent: 20,
  ...changes,
});

const steps: Record<string, unknown>[] = [
  { op: "viewer", member: "m0" },
  { op: "viewer", member: "m1" },
  { op: "viewer", member: "m4" },
  { op: "tick" },
  { op: "overview", viewer: "local" },
  { op: "overview", viewer: "m1" },
  { op: "overview", viewer: "m2" },
  { op: "addJob", viewer: "local", prompt: "x", agentId: "zz" },
  { op: "addJob", viewer: "m1", prompt: "x", agentId: "a1" },
  { op: "addJob", viewer: "m1", prompt: "x", agentId: "a3" },
  { op: "addJob", viewer: "local", prompt: "x", agentId: "a3" },
  { op: "addJob", viewer: "local", prompt: "x", agentId: "a4" },
  { op: "addJob", viewer: "m2", prompt: "x", agentId: "a5" },
  { op: "addJob", viewer: "m1", prompt: "Write the weekly report", agentId: "a2" },
  { op: "addJob", viewer: "local", prompt: "Clean the backlog", agentId: "a1" },
  { op: "tick" },
  { op: "file" },
  { op: "startJob", viewer: "local", job: 0 },
  { op: "startJob", viewer: "local", jobId: "missing" },
  { op: "removeJob", viewer: "m1", jobId: "missing" },
  { op: "saveSettings", viewer: "local", settings: settings({ jobMode: "auto" }) },
  { op: "addJob", viewer: "local", prompt: "Second job", agentId: "a1" },
  { op: "setTask", agentId: "a1", taskId: "task-1", state: "completed" },
  { op: "tick" },
  { op: "addJob", viewer: "local", prompt: "fail me", agentId: "a1" },
  { op: "setTask", agentId: "a1", taskId: "task-2", state: "failed" },
  { op: "tick" },
  { op: "startJob", viewer: "local", job: 0 },
  { op: "saveSettings", viewer: "local", settings: settings({ floorPercent: 90 }) },
  { op: "startJob", viewer: "local", job: 0 },
  { op: "removeJob", viewer: "local", job: 0 },
  { op: "saveSettings", viewer: "m1", settings: settings({ hidden: true, minLeftPercent: 96 }) },
  { op: "overview", viewer: "local" },
  { op: "overview", viewer: "m1" },
  ...Array.from({ length: 20 }, (_, index) => ({ op: "addJob", viewer: "m1", prompt: `Job ${index}`, agentId: "a2" })),
  { op: "removeJob", viewer: "m1", job: 3 },
  { op: "file" },
  { op: "decode", kind: "settings", value: settings({ minLeftPercent: 10.0, extra: 1 }) },
  { op: "decode", kind: "settings", value: settings({ resetWithinHours: 169 }) },
  { op: "decode", kind: "settings", value: null },
  { op: "decode", kind: "addJob", value: { prompt: "  run it \n", agentId: "a1", extra: 1 } },
  { op: "decode", kind: "addJob", value: { prompt: " \t ", agentId: "a1" } },
  { op: "decode", kind: "addJob", value: { prompt: "x", agentId: "" } },
  { op: "decode", kind: "job", value: { jobId: "j1", extra: true } },
  { op: "decode", kind: "job", value: { jobId: 3 } },
  { op: "decode", kind: "job", value: [] },
];

const log: unknown[] = [];
let taskCount = 0;
const tasks: Record<string, { id: string; state: string }[]> = {};

setPersonAccountsSource({
  ...personAccounts(),
  ownerOf: (accountId) => world.accountOwners[accountId] ?? null,
  poolOn: (memberId, provider) => world.poolOn[`${memberId}:${provider}`] ?? false,
});

const agents = {
  getUsage: () => Effect.succeed(world.signIns as never),
  getProviderAccountUsage: () => Effect.succeed(world.extra as never),
  listAgents: () => world.agents as never,
  startTask: (input: { agentId: string; text: string }, sender?: unknown) => {
    log.push(["startTask", input, sender ?? null]);
    if (input.text === "fail me") return Effect.fail(new Error("The task did not start."));
    taskCount += 1;
    const id = `task-${taskCount}`;
    (tasks[input.agentId] ??= []).push({ id, state: "running" });
    return Effect.succeed({ id });
  },
  listTasks: (agentId: string) => ({ tasks: tasks[agentId] ?? [] }),
  emit: (_name: "event", event: unknown, memberId?: string) => {
    log.push(["emit", event, memberId ?? null]);
    return true;
  },
  on: () => undefined,
  off: () => undefined,
};

const providerAccounts = {
  list: () => ({
    providers: world.status.providers.flatMap((row) =>
      row.accounts
        ? [{ provider: row.id, accounts: row.accounts.map(({ models: _models, ...account }) => account) }]
        : [],
    ),
    agents: [],
  }),
  pools: () => ({
    pools: world.status.providers.flatMap((row) =>
      row.accounts && row.accountPool ? [{ provider: row.id, ...row.accountPool }] : [],
    ),
  }),
};

const member = (id: string) => world.members.find((candidate) => candidate.id === id) ?? null;
const folder = mkdtempSync(join(tmpdir(), "leftover-record-"));
const path = join(folder, "codebot-leftover-limits-v1.json");
const leftover = createLeftoverHost({
  path,
  agents: agents as never,
  providerAccounts: providerAccounts as never,
  team: {
    configured: world.configured,
    listMembers: () => world.members as never,
    getOwnerMemberId: () => world.ownerMemberId,
  },
  host: () => ({
    memberAgentLevel: (memberId, agentId) => world.agentLevels[`${memberId}:${agentId}`] ?? "none",
    pushLeftover: (memberId, event) => {
      log.push(["push", memberId, event]);
    },
  }),
  ownerSender: () => world.conversationSender,
  personPool: (personKey, provider) => {
    const found = world.configured ? member(personKey) : null;
    if (!found || canAdministerServer(found.role as never)) return undefined;
    const people = personAccounts();
    if (!people.poolOn(personKey, provider)) return [];
    return world.personRows
      .filter((row) => row.provider === provider && row.state === "connected" && people.ownerOf(row.id) === personKey)
      .map((row) => row.id);
  },
});

const viewer = (key: string) =>
  key === "local" ? leftover.localViewer() : leftover.teamApi.viewer(member(key) as never);
const failure = (error: unknown) => ({
  error: { message: error instanceof Error ? error.message : String(error), reference: errorReference(error) },
});
const jobId = (step: Record<string, unknown>) => {
  if (typeof step.jobId === "string") return step.jobId;
  return leftover.store.get(viewer(step.viewer as string).key).jobs[step.job as number]?.id ?? "none";
};
const decoders: Record<string, (value: unknown) => unknown> = {
  settings: parseLeftoverSettings,
  addJob: parseAddLeftoverJob,
  job: parseLeftoverJobInput,
  overview: decodeLeftoverOverview,
};

async function run(step: Record<string, unknown>): Promise<unknown> {
  const service = leftover.service;
  switch (step.op) {
    case "viewer":
      return viewer(step.member as string);
    case "tick":
      return runCauseEffect(service.tick());
    case "overview":
      return runCauseEffect(service.overview(viewer(step.viewer as string)));
    case "saveSettings":
      return runCauseEffect(service.saveSettings(viewer(step.viewer as string), step.settings as never));
    case "addJob":
      return runCauseEffect(
        service.addJob(viewer(step.viewer as string), {
          prompt: step.prompt as string,
          agentId: step.agentId as string,
        }),
      );
    case "removeJob":
      return runCauseEffect(service.removeJob(viewer(step.viewer as string), jobId(step)));
    case "startJob":
      return runCauseEffect(service.startJob(viewer(step.viewer as string), jobId(step)));
    case "setTask": {
      const task = tasks[step.agentId as string]?.find((candidate) => candidate.id === step.taskId);
      if (task) task.state = step.state as string;
      return null;
    }
    case "file":
      return JSON.parse(readFileSync(path, "utf8"));
    case "decode":
      return decoders[step.kind as string]!(step.value);
  }
  throw new Error(`unknown step ${String(step.op)}`);
}

const recorded: unknown[] = [];
for (const step of steps) {
  log.length = 0;
  let outcome: Record<string, unknown>;
  try {
    const result = await run(step);
    outcome = { result: result === undefined ? null : result };
  } catch (error) {
    outcome = failure(error);
  }
  recorded.push({ step, ...outcome, log: [...log] });
}
rmSync(folder, { recursive: true, force: true });

const ids = new Map<string, string>();
const text = JSON.stringify({ world, steps: recorded }, null, 1).replace(
  /[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}/g,
  (id) => {
    if (!ids.has(id)) ids.set(id, `uuid-${ids.size + 1}`);
    return ids.get(id)!;
  },
);
const out = join(dirname(fileURLToPath(import.meta.url)), "..", "tests", "fixtures", "leftover.json");
mkdirSync(dirname(out), { recursive: true });
writeFileSync(out, `${text}\n`);
console.log(`recorded ${recorded.length} steps to ${out}`);
