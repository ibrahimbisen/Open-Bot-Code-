// biome-ignore-all lint: fixture recorder script, run by hand with bun; it feeds loose JSON to the code under test.
// Records tests/fixtures/agent-update.json: what the Electron app does for `AgentService.updateAgent` and
// `#applyAgentUpdate(input, initiatingAgentId, move, queueWhileBusy)` (AGENT-PROV, `providers/agent_update.rs`).
//
// Each scenario runs on a temporary folder with the REAL AgentStore, CodeBotDatabase, ConversationRuntime,
// AgentThreadStore and AgentTasks. The glue of AgentService (`updateAgent`, `#modelChosen`, `#accountPin`,
// `#withAccountModel`, `#modelForAccount`, `#applyFieldsNow`, `#settleStaleTaskTurns`, `#applyAgentUpdate`,
// `#returnWithChosenEffort`, `#appendModelSwitchMarker`, `#appendSystemMessage`, `#agentModels`, `#pooled`) is COPIED
// from agent-service.ts with `this.#x` turned into the stand-ins below. The stand-ins give what the Rust host gives
// today:
// - providers: the fallback model list of the real ModelCatalog (no provider has listed its own models), the initial
//   provider status, no added account or pool, `requireProviderOn` as ProviderRuntime does it, and `ensureProvider`
//   that succeeds for the scenario's `ready` providers (the Rust replay starts fake CLIs for them);
// - an empty mailbox (no delivery), no channel task, no custom endpoint (`#endpoints.available()` is the provider
//   list), no person pool, no work steps to carry over, no duplication in progress;
// - the REAL UsageLimitGate over the store: its `emit` and `emitRuntimeSnapshot` hooks are the events of the step,
//   `scheduleDrain`, `held` and `released` go to `trace`, and `readUsage` reads nothing (the steps name the reset);
// - provider accounts: none, unless the scenario lists `accounts` (the Rust host has no ProviderAccounts yet: those
//   scenarios are replayed by an ignored test until it does);
// - drain, browser tabs, attention and the runtime snapshot: the calls are kept in `trace` (not compared); the
//   runtime snapshot event is kept as `{ type: "runtime-snapshot" }`.
//
// After each step the file keeps the result (the agent) or the error ({ message, reference }, the cause that the
// local handler throws), the agent events of the step in order, the stored agents and the provider sessions of every
// agent's main thread. Agent ids, thread ids, session ids, uuids, times and the temporary folder are written as
// <agent:n>, <uuid>, <time> and <root> by both sides.
// Run from the repo root:  $OBC/tools/heavy.sh bun crates/agent-host/tools/record-agent-update.ts
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const root = join(here, "..", "..", "..");
const out = join(here, "..", "tests", "fixtures");
mkdirSync(out, { recursive: true });

const clone = <T>(v: T): T => JSON.parse(JSON.stringify(v ?? null));

const { Effect, Scope } = await import("effect");
const { AgentStore } = await import(join(root, "src/backend/agent-store.ts"));
const { CodeBotDatabase } = await import(join(root, "src/backend/codebot-database.ts"));
const { ConversationRuntime } = await import(join(root, "src/backend/agent/conversation-runtime.ts"));
const { AgentThreadStore } = await import(join(root, "src/backend/agent-threads/agent-thread-store.ts"));
const { AgentTasks } = await import(join(root, "src/backend/agent-tasks/agent-tasks.ts"));
const { ModelCatalog } = await import(join(root, "src/backend/agent/model-catalog.ts"));
const { runCauseEffect } = await import(join(root, "src/backend/effect-boundary.ts"));
const { errorReference } = await import(join(root, "packages/user-errors/src/reference.ts"));
const { sourceText } = await import("@codebot/i18n/source");
const { AGENT_TASK_LIMIT_DEFAULT, agentTaskLimit } = await import(
  join(root, "packages/contracts/src/ipc-agent-tasks.ts")
);
const { AgentSettingsRefused } = await import(join(root, "src/backend/agent/agent-settings-refused.ts"));
const { modelUnavailableError, newAgentStartingModel } = await import(join(root, "src/backend/agent/model-choice.ts"));
const { standingProfileChanged } = await import(join(root, "src/backend/agent/profile-save.ts"));
const { agentProviderAccount, providerForAgent, providerLabel } = await import(
  join(root, "src/backend/agent/thread-items.ts")
);
const { agentBrowserProfile, sameAgentBrowserProfile } = await import(
  join(root, "packages/contracts/src/ipc-browser-profiles.ts")
);
const { sameAgentModelChoice } = await import(join(root, "packages/contracts/src/ipc-agents.ts"));
const { DEFAULT_PROVIDER_ACCOUNT_ID } = await import(join(root, "packages/contracts/src/ipc-agent-status.ts"));
const { MODEL_SWITCH_ITEM_TYPES } = await import(join(root, "packages/contracts/src/ipc-conversation-events.ts"));
const { customAgentIdOfModel, agentProviderDescriptor, AGENT_PROVIDERS } = await import(
  join(root, "packages/contracts/src/agent-providers.ts")
);
const { lockEnforced } = await import(join(root, "src/backend/lock/lock-level.ts"));
const { canConfineProcesses } = await import(join(root, "src/backend/process-confinement.ts"));
const { sortConversationMessages } = await import(join(root, "packages/contracts/src/conversation-order.ts"));
const { UsageLimitGate } = await import(join(root, "src/backend/agent/usage-limit-gate.ts"));
const { CLAUDE_API_KEY_ACCOUNT_ID } = await import(
  join(root, "packages/contracts/src/team-protocol/claude-api-key-v1.ts")
);

const NOT_READY = () => new Error(sourceText("error.app.notReady"));

/// The empty mailbox of the Rust host (no delivery, no request).
const emptyMailbox: any = {
  taskWork: () => new Map(),
  awaitedThreadRequests: () => [],
  laneActive: () => false,
  taskBusy: () => false,
  taskIdForDelivery: () => null,
  deliveryForKey: () => null,
  taskIdForKey: () => null,
  getDelivery: () => null,
  findDeliveriesByTurn: () => [],
  startingDeliveriesForAgent: () => [],
  hasUnfinishedDelivery: () => false,
  hasStartedDelivery: () => false,
  nextQueued: () => null,
  openTeammateRequestIds: () => [],
  openRequestsHeldByTask: () => [],
  requestSenderAgentId: () => null,
  taskRequesterIds: () => [],
  requestsLeftByTask: () => [],
  taskAwaitsTeammate: () => false,
  taskAwaitsAgent: () => false,
  unfinishedTaskDeliveries: () => [],
  queuedTaskMessages: () => [],
  enqueue: () => Effect.fail({ cause: NOT_READY() }),
  returnTaskAnswers: () => Effect.succeed(0),
  deleteTaskMessages: () => Effect.void,
};

const RUNTIME_UPDATE_KEYS: ReadonlySet<string> = new Set([
  "agentId",
  "provider",
  "model",
  "reasoningEffort",
  "providerAccountId",
  "leaveUsageLimit",
]);
const PROVIDER_BOUND_UPDATE_KEYS: ReadonlySet<string> = new Set(["access", "fastMode", "ultrafast"]);
function withoutRuntimeFields(update: any): any {
  const fields: any = { ...update };
  for (const key of RUNTIME_UPDATE_KEYS) if (key !== "agentId") Reflect.deleteProperty(fields, key);
  return fields;
}
const MODEL_SWITCH_TEXT = {
  "usage-limit": "status.agent.modelSwitchedForLimit",
  "usage-limit-ended": "status.agent.modelReturnedAfterLimit",
  "provider-error": "status.agent.modelSwitchedForError",
  "provider-error-ended": "status.agent.modelReturnedAfterError",
} as const;
function agentModelChoice(agent: any): any {
  return {
    provider: agent.provider,
    model: agent.model,
    ...(agent.providerAccountId ? { providerAccountId: agent.providerAccountId } : {}),
  };
}
function workspaceOnlyUnavailable(provider: string): boolean {
  return agentProviderDescriptor(provider).workspaceEnforcement === "confined-process" && !canConfineProcesses();
}
function usageLimitOf(choice: any): any {
  return { provider: choice.provider, accountId: agentProviderAccount(choice), model: choice.model };
}

/// A reset time far in the future (2100-01-01), the same on every run.
const FAR_RESET = 4_102_444_800;

type Step = {
  op: "update" | "apply" | "seed" | "thread" | "session" | "busy" | "reach" | "fail" | "complete";
  agent: string;
  input?: Record<string, unknown>;
  initiating?: string;
  move?: string | null;
  queue?: boolean;
  provider?: string;
  external?: string;
  turn?: string;
  model?: string | null;
  spent?: boolean;
  note?: string;
};
type Scenario = {
  name: string;
  off?: string[];
  ready?: string[];
  accounts?: Record<string, { id: string; label: string; email: string }[]>;
  agents: string[];
  steps: Step[];
};

const scenarios: Scenario[] = [
  {
    name: "fields and models on one provider",
    agents: ["a1", "a2"],
    steps: [
      { op: "update", agent: "a1", input: { name: "Ada Lovelace", title: "Analyst" }, note: "fields only" },
      { op: "update", agent: "missing", input: { name: "Nobody" }, note: "unknown agent" },
      { op: "update", agent: "a1", input: { model: "gpt-5.6-terra" }, note: "model on the same provider" },
      {
        op: "update",
        agent: "a1",
        input: { model: "gpt-5.6-terra", reasoningEffort: "ultra" },
        note: "model and effort",
      },
      { op: "update", agent: "a1", input: { reasoningEffort: "high" }, note: "effort only" },
      { op: "update", agent: "a1", input: { model: "no-such-model" }, note: "unlisted model" },
      {
        op: "update",
        agent: "a1",
        input: { provider: "codex", model: "no-such-model" },
        note: "unlisted model with provider",
      },
      { op: "update", agent: "a1", input: { provider: "claude" }, note: "provider without a model" },
      { op: "update", agent: "a1", input: { providerAccountId: "work" }, note: "unknown account" },
      { op: "update", agent: "a1", input: { providerAccountId: "default" }, note: "the default account" },
      { op: "update", agent: "a1", input: { access: "workspace" }, note: "lock the workspace" },
      { op: "update", agent: "a1", input: { access: "full" }, note: "unlock" },
      {
        op: "update",
        agent: "a1",
        input: { additionalFolders: ["/tmp/one"], computerUse: false },
        note: "profile change",
      },
      { op: "update", agent: "a1", input: { memory: false }, note: "memory off" },
      { op: "update", agent: "a2", input: { name: "  " }, note: "invalid name" },
      {
        op: "update",
        agent: "a2",
        input: { model: "gpt-6-luna", reasoningEffort: "ultra" },
        note: "an effort that the model lacks",
      },
      { op: "update", agent: "a2", input: { taskLimit: 2 }, note: "task limit" },
      { op: "update", agent: "a1", input: { name: "By an agent" }, initiating: "a2", note: "an agent initiates" },
    ],
  },
  {
    name: "a model change updates the active provider session",
    agents: ["a1"],
    steps: [
      { op: "thread", agent: "a1" },
      { op: "session", agent: "a1", provider: "codex", external: "codex-thread-1" },
      { op: "update", agent: "a1", input: { model: "gpt-5.6-sol" } },
      { op: "update", agent: "a1", input: { reasoningEffort: "xhigh" } },
      { op: "update", agent: "a1", input: { name: "Renamed" }, note: "no runtime field: the session stays" },
    ],
  },
  {
    name: "switch the provider and keep the thread",
    ready: ["codex", "claude"],
    agents: ["a1", "a2"],
    steps: [
      { op: "thread", agent: "a1" },
      { op: "session", agent: "a1", provider: "codex", external: "codex-thread-1" },
      { op: "update", agent: "a1", input: { provider: "claude", model: "claude-sonnet-5" }, note: "idle switch" },
      { op: "session", agent: "a1", provider: "claude", external: "claude-session-1" },
      {
        op: "update",
        agent: "a1",
        input: { provider: "codex", model: "gpt-6-luna", reasoningEffort: "max" },
        note: "switch back",
      },
      { op: "update", agent: "a2", input: { provider: "claude", model: "claude-haiku-5-5" }, note: "no thread yet" },
      {
        op: "update",
        agent: "a2",
        input: { provider: "codex", model: "claude-opus-5" },
        note: "a model of another provider",
      },
    ],
  },
  {
    name: "a busy agent queues or refuses the switch",
    ready: ["codex", "claude"],
    agents: ["a1"],
    steps: [
      { op: "thread", agent: "a1" },
      { op: "session", agent: "a1", provider: "codex", external: "codex-thread-1" },
      { op: "busy", agent: "a1", turn: "turn-busy-1" },
      { op: "update", agent: "a1", input: { model: "gpt-5.6-terra" }, note: "a model of the same provider while busy" },
      {
        op: "apply",
        agent: "a1",
        input: { provider: "claude", model: "claude-sonnet-5" },
        move: null,
        queue: false,
        note: "refused while busy",
      },
      {
        op: "update",
        agent: "a1",
        input: { provider: "claude", model: "claude-sonnet-5", reasoningEffort: "medium" },
        note: "queued while busy",
      },
      { op: "update", agent: "a1", input: { model: "claude-opus-5" }, note: "change the queued model" },
      { op: "update", agent: "a1", input: { reasoningEffort: "ultra" }, note: "change the queued effort" },
      {
        op: "update",
        agent: "a1",
        input: { model: "gpt-5.6-sol" },
        note: "a model of the running provider drops the queue",
      },
      { op: "update", agent: "a1", input: { provider: "claude", model: "claude-sonnet-5" }, note: "queue again" },
      {
        op: "update",
        agent: "a1",
        input: { provider: "claude", model: "claude-haiku-5-5", name: "Queued name" },
        note: "queued with a field now",
      },
      {
        op: "update",
        agent: "a1",
        input: { provider: "claude", model: "claude-sonnet-5", access: "workspace" },
        note: "provider-bound field",
      },
      { op: "update", agent: "a1", input: { name: "Plain" }, note: "a field while busy" },
    ],
  },
  {
    name: "usage limit moves",
    agents: ["a1", "a2", "a3"],
    steps: [
      { op: "thread", agent: "a1" },
      {
        op: "apply",
        agent: "a1",
        input: { model: "gpt-5.6-luna", leaveUsageLimit: true },
        move: "provider-error",
        note: "fail over",
      },
      {
        op: "apply",
        agent: "a1",
        input: { model: "gpt-6-luna", reasoningEffort: "low" },
        move: "return",
        note: "return",
      },
      {
        op: "seed",
        agent: "a2",
        input: { usageLimitReturn: { provider: "codex", model: "gpt-6-luna", reasoningEffort: "low" } },
      },
      { op: "update", agent: "a2", input: { reasoningEffort: "max" }, note: "a chosen effort goes into the return" },
      { op: "update", agent: "a2", input: { reasoningEffort: "ultra" }, note: "an effort the return model lacks" },
      { op: "update", agent: "a2", input: { model: "gpt-6-luna" }, note: "moving to the return target clears it" },
      {
        op: "seed",
        agent: "a2",
        input: {
          model: "gpt-5.6-terra",
          usageLimitReturn: { provider: "codex", model: "gpt-6-luna", reasoningEffort: "low" },
        },
      },
      {
        op: "apply",
        agent: "a2",
        input: { model: "gpt-6-luna", reasoningEffort: "low" },
        move: "return",
        note: "return after a limit",
      },
      {
        op: "seed",
        agent: "a3",
        input: {
          usageLimitReturn: { provider: "codex", model: "gpt-6-luna", reasoningEffort: "low", cause: "provider-error" },
        },
      },
      { op: "thread", agent: "a3" },
      {
        op: "apply",
        agent: "a3",
        input: { model: "gpt-6-luna", reasoningEffort: "low" },
        move: "return",
        note: "return after an error",
      },
      {
        op: "apply",
        agent: "a3",
        input: { model: "gpt-5.6-terra", leaveUsageLimit: true },
        move: null,
        note: "leave without a hold",
      },
      { op: "apply", agent: "a3", input: { model: "gpt-5.6-sol" }, move: "pool", note: "a pool move keeps the return" },
    ],
  },
  {
    name: "held and spent balance",
    agents: ["a1", "a2"],
    steps: [
      { op: "thread", agent: "a1" },
      { op: "thread", agent: "a2" },
      { op: "seed", agent: "a2", input: { model: "gpt-5.6-sol" } },
      { op: "reach", agent: "a1", note: "a usage limit holds a1" },
      { op: "update", agent: "a1", input: { name: "Held name" }, note: "a field while held" },
      {
        op: "update",
        agent: "a1",
        input: { backupModels: { automatic: false, order: [{ provider: "codex", model: "gpt-5.6-terra" }] } },
        note: "backup models while held",
      },
      {
        op: "apply",
        agent: "a1",
        input: { model: "gpt-5.6-terra", leaveUsageLimit: true },
        move: null,
        note: "leave the held model",
      },
      { op: "fail", agent: "a2", spent: true, note: "the balance of a2's model is spent" },
      {
        op: "apply",
        agent: "a2",
        input: { model: "gpt-5.6-terra", leaveUsageLimit: true },
        move: "provider-error",
        note: "fail over from a spent balance",
      },
      { op: "fail", agent: "a2", spent: false, note: "a provider error on the new model" },
      {
        op: "apply",
        agent: "a2",
        input: { model: "gpt-5.6-luna", leaveUsageLimit: true },
        move: "provider-error",
        note: "fail over from an error",
      },
      { op: "update", agent: "a2", input: { model: "gpt-6-luna" }, note: "a move onto the held model" },
      { op: "complete", agent: "a2", note: "a turn completes: the limit ends" },
      { op: "update", agent: "a2", input: { name: "Free again" }, note: "a field after the release" },
    ],
  },
  {
    name: "an account change",
    ready: ["codex"],
    accounts: { codex: [{ id: "a00000000000000a1", label: "Work", email: "work@example.test" }] },
    agents: ["a1", "a2"],
    steps: [
      { op: "thread", agent: "a1" },
      { op: "session", agent: "a1", provider: "codex", external: "codex-thread-1" },
      { op: "update", agent: "a1", input: { providerAccountId: "a00000000000000a1" }, note: "an added account" },
      { op: "update", agent: "a1", input: { providerAccountId: "a00000000000000b2" }, note: "an unknown account" },
      { op: "busy", agent: "a1", turn: "turn-busy-1" },
      { op: "update", agent: "a1", input: { providerAccountId: null }, note: "back to the default while busy" },
      { op: "thread", agent: "a2" },
      { op: "update", agent: "a2", input: { providerAccountId: "a00000000000000a1" }, note: "a2 on the added account" },
      { op: "reach", agent: "a2", note: "the work account reaches its limit" },
      {
        op: "apply",
        agent: "a2",
        input: { providerAccountId: null, leaveUsageLimit: true },
        move: null,
        note: "leave the limited account",
      },
    ],
  },
  {
    name: "an off provider",
    off: ["claude"],
    ready: ["codex"],
    agents: ["a1"],
    steps: [
      { op: "update", agent: "a1", input: { provider: "claude", model: "claude-sonnet-5" }, note: "off provider" },
      { op: "update", agent: "a1", input: { model: "gpt-5.6-sol" } },
    ],
  },
];

const results: any[] = [];
for (const scenario of scenarios) results.push(await runScenario(scenario));
writeFileSync(join(out, "agent-update.json"), `${JSON.stringify({ scenarios: results }, null, 1)}\n`);
console.log(`wrote ${results.length} scenarios, ${results.reduce((n, s) => n + s.steps.length, 0)} steps`);
process.exit(0);

async function runScenario(scenario: Scenario) {
  const folder = mkdtempSync(join(tmpdir(), "codebot-agent-update-"));
  const userData = join(folder, "userData");
  const home = join(folder, "home");
  mkdirSync(userData, { recursive: true });
  mkdirSync(home, { recursive: true });
  const off = new Set(scenario.off ?? []);
  const ready = new Set(scenario.ready ?? []);
  const ids: Record<string, string> = {};
  let events: any[] = [];
  let trace: string[] = [];

  const db = new CodeBotDatabase(userData);
  const store = new AgentStore(userData, home, db);
  await runCauseEffect(store.initialize());
  let tasks: any;
  const emit = (event: any) => {
    if (tasks?.event(event)) return;
    events.push(clone(event));
  };
  const scope = Effect.runSync(Scope.make());
  const conversation = new ConversationRuntime(store, emit, () => store.list());
  const threads = new AgentThreadStore(db);
  tasks = new AgentTasks({
    store: threads,
    mailbox: emptyMailbox,
    conversation,
    hooks: {
      emit,
      agent: (agentId: string) => store.get(agentId),
      defaultTaskLimit: () => AGENT_TASK_LIMIT_DEFAULT,
      hold: () => null,
      queued: () => {},
      turnActive: (agentId: string, threadId: string) => db.readActiveTurnId(agentId, threadId) !== null,
      archived: () => Effect.void,
      turnAnswer: () => null,
      closeTask: () => Effect.void,
      fork: (work: any) => {
        Effect.runFork(work.pipe(Effect.forkIn(scope, { startImmediately: true })));
      },
    },
  });
  const catalog = new ModelCatalog({} as any);
  // The initial rows; the `ready` providers have started (the Rust replay starts their fake CLIs before the steps).
  const initialRows = AGENT_PROVIDERS.map((id: string) =>
    ready.has(id)
      ? { id, state: "available", version: "9.9.9", message: null }
      : { id, state: "not-started", version: null, message: null },
  );
  const providers = {
    listModels: () => catalog.list().filter((model: any) => !off.has(model.provider)),
    status: () => ({
      providers: clone(initialRows).map((row: any) =>
        scenario.accounts?.[row.id] ? { ...row, accounts: clone(scenario.accounts[row.id]) } : row,
      ),
    }),
    accountModels: () => [],
    accountPool: () => null,
    hasProviderAccount: (provider: string, accountId: string) =>
      (scenario.accounts?.[provider] ?? []).some((account) => account.id === accountId),
    preferredProvider: () => "codex",
    preferredModel: () => null,
    requireProviderOn: (provider: string) => {
      if (off.has(provider)) throw new Error(sourceText("error.provider.off", { provider: providerLabel(provider) }));
    },
    ensureProvider: (provider: string) =>
      Effect.sync(() => {
        trace.push(`ensureProvider ${provider}`);
        if (off.has(provider)) throw new Error(sourceText("error.provider.off", { provider: providerLabel(provider) }));
        if (!ready.has(provider)) throw new Error(`The recorder has no ${provider} provider.`);
      }),
  };
  const drain = { scheduleDrain: (agentId: string) => trace.push(`scheduleDrain ${agentId}`) };
  const listAgents = () => store.list();
  const emitRuntimeSnapshot = () => emit({ type: "runtime-snapshot" });
  const usageLimits = new UsageLimitGate({
    store,
    hooks: {
      emit,
      emitRuntimeSnapshot,
      scheduleDrain: (agentId: string) => drain.scheduleDrain(agentId),
      readUsage: () => Effect.succeed(null),
      held: (agentIds: readonly string[]) => Effect.sync(() => trace.push(`held ${agentIds.join(" ")}`)),
      released: (limit: any) => Effect.sync(() => trace.push(`released ${limit.provider} ${limit.model}`)),
    },
  });
  const emitError = (code: string, error: any, agentId?: string) =>
    emit({
      type: "error",
      ...(agentId ? { agentId } : {}),
      code,
      message: error instanceof Error ? error.message : String(error),
    });
  const fail = (cause: unknown) => {
    throw cause;
  };
  const updateStored = async (input: any, initiatingAgentId?: string) =>
    await runCauseEffect(store.updateAgent(input, initiatingAgentId));

  // ---- the glue of AgentService (agent-service.ts), copied ----
  const agentModels = (agent: any) => {
    const models = providers.listModels();
    const own = (providers.accountModels() as any[]).filter(
      (option: any) => !models.some((model: any) => model.provider === option.provider && model.id === option.id),
    );
    return own.length ? [...models, ...own] : models;
  };
  const pooled = (choice: any, _agentId: string | undefined) => {
    if (choice.provider === "claude" && choice.providerAccountId === CLAUDE_API_KEY_ACCOUNT_ID) return false;
    return null ?? providers.accountPool() !== null;
  };
  const preference = () => ({ provider: providers.preferredProvider(), model: providers.preferredModel() });
  const accountPin = (input: any, move: any, initiatingAgentId: string | undefined, next: any) => {
    if (move !== null || input.leaveUsageLimit) return undefined;
    if (initiatingAgentId === undefined)
      return input.provider !== undefined || input.model !== undefined || input.providerAccountId !== undefined
        ? null
        : undefined;
    if (input.providerAccountId === undefined) return undefined;
    if (!next || !pooled(next, input.agentId)) return null;
    if (next.providerAccountId) return next.providerAccountId;
    return input.providerAccountId === DEFAULT_PROVIDER_ACCOUNT_ID ? DEFAULT_PROVIDER_ACCOUNT_ID : null;
  };
  const modelForAccount = (choice: any, accountId: string | undefined) => {
    const lists = (models: any[]) =>
      models.some((model) => model.provider === choice.provider && model.id === choice.model);
    const models = agentModels({ provider: choice.provider, providerAccountId: accountId });
    if (lists(models) || !lists(providers.accountModels())) return null;
    const model = newAgentStartingModel(choice.provider, models, preference());
    if (!model) return null;
    return {
      model: model.id,
      reasoningEffort: model.supportedReasoningEfforts.includes(choice.reasoningEffort)
        ? choice.reasoningEffort
        : model.defaultReasoningEffort,
    };
  };
  const withAccountModel = (input: any) => {
    if (input.providerAccountId === undefined || input.model !== undefined || input.provider !== undefined)
      return input;
    const agent = store.get(input.agentId);
    const model = agent
      ? modelForAccount({ ...agent, provider: providerForAgent(agent) }, input.providerAccountId ?? undefined)
      : null;
    return model ? { ...input, ...model } : input;
  };
  const appendSystemMessage = (agentId: string, message: any, eventType: string) => {
    conversation.withConversationTransaction(agentId, ({ threadId, snapshot }: any) => {
      snapshot.messages.push(message);
      sortConversationMessages(snapshot.messages);
      snapshot.revision = db.appendConversationMessage({
        agentId,
        threadId,
        activeTurnId: snapshot.activeTurnId,
        message,
        eventType,
      });
      return { result: undefined, snapshot };
    });
  };
  const appendModelSwitchMarker = (agent: any, reason: string, left: any, spent: boolean) => {
    const joined = agentModelChoice(agent);
    const accountOnly = left !== undefined && left.provider === joined.provider && left.model === joined.model;
    const name = (choice: any, email: boolean) => {
      const model =
        agentModels(choice).find((option: any) => option.provider === choice.provider && option.id === choice.model)
          ?.name ?? choice.model;
      if (!accountOnly) return model;
      const id = choice.providerAccountId ?? DEFAULT_PROVIDER_ACCOUNT_ID;
      const account = (providers.status().providers as any[])
        .find((status) => status.id === choice.provider)
        ?.accounts?.find((candidate: any) => candidate.id === id);
      const accountName = account?.label || (email ? account?.email : null);
      return accountName ? `${accountName} · ${model}` : model;
    };
    const note = (email: boolean) => {
      const model = name(joined, email);
      if (spent && left)
        return sourceText("status.agent.modelSwitchedForSpentBalance", { previous: name(left, email), model });
      if (reason === "model-removed")
        return sourceText("status.agent.modelSwitchedForRemovedModel", {
          previous: name(left ?? joined, email),
          model,
        });
      return sourceText((MODEL_SWITCH_TEXT as any)[reason], { model });
    };
    const text = note(true);
    trace.push(`channels.noteModelSwitch ${agent.id} ${(MODEL_SWITCH_ITEM_TYPES as any)[reason]}`);
    const next = emptyMailbox.nextQueued(agent.id);
    const turnId = next && !next.resumeAfterUsageLimit && !next.planContinuation ? next.delivery.id : undefined;
    try {
      appendSystemMessage(
        agent.id,
        {
          id: `model-switch-${crypto.randomUUID()}`,
          ...(turnId ? { turnId } : {}),
          author: "system",
          source: "system",
          text,
          createdAt: new Date().toISOString(),
          status: "completed",
          itemType: (MODEL_SWITCH_ITEM_TYPES as any)[reason],
        },
        "thread.model-switched",
      );
    } catch (error) {
      emitError("model_switch_marker_failed", error, agent.id);
    }
  };
  const returnWithChosenEffort = (agent: any, effort: any) => {
    const returnTo = agent?.usageLimitReturn;
    if (!returnTo || effort === undefined || effort === agent.reasoningEffort) return undefined;
    const model = agentModels(returnTo).find(
      (option: any) => option.provider === returnTo.provider && option.id === returnTo.model,
    );
    if (model && !model.supportedReasoningEfforts.includes(effort)) return undefined;
    return { ...returnTo, reasoningEffort: effort };
  };
  const settleStaleTaskTurns = async (agentId: string) => {
    const stale = conversation.workingTaskSnapshots(agentId).flatMap(({ activeTurnId: turnId, threadId }: any) => {
      if (!turnId || !threadId) return [];
      trace.push(`stale task turn ${turnId}`);
      return [];
    });
    void stale;
  };
  const applyAgentUpdate = async (
    input: any,
    initiatingAgentId?: string,
    move: any = null,
    queueWhileBusy = false,
  ): Promise<any> => {
    const returning = move === "return";
    const failingOver = move === "provider-error";
    const handedOverThreads = (previous: any) => [
      ...(previous.threadId ? [previous.threadId] : []),
      ...tasks.threadIdsForAgent(previous.id),
    ];
    const idleRefusal = (previous: any) => {
      const hasPendingWork =
        move === null && usageLimits.mayDrain(input.agentId)
          ? emptyMailbox.hasUnfinishedDelivery(input.agentId)
          : emptyMailbox.hasStartedDelivery(input.agentId);
      const activeTurn =
        conversation.anyWorkingSnapshot(input.agentId)?.activeTurnId ??
        (previous.threadId ? db.readActiveTurnId(input.agentId, previous.threadId) : null);
      if (conversation.workingTaskSnapshots(input.agentId).length > 0)
        return sourceText("error.agent.waitForTasksBeforeProviderChange");
      if (hasPendingWork || activeTurn) return sourceText("error.agent.waitBeforeProviderChange");
      return null;
    };
    const requireIdle = (previous: any) => {
      const refusal = idleRefusal(previous);
      if (refusal !== null) throw new AgentSettingsRefused(refusal);
    };
    if (input.provider !== undefined || input.model !== undefined || input.providerAccountId !== undefined)
      await settleStaleTaskTurns(input.agentId);
    const { previous, requestedModel, requestedProvider, previousAccount, requestedAccount } = (() => {
      conversation.requireKnownAgent(input.agentId);
      const previous = store.get(input.agentId);
      const modelProvider = input.provider ?? (previous ? providerForAgent(previous) : undefined);
      const requestedModel = input.model
        ? (providers
            .listModels()
            .find((model: any) => model.id === input.model && (!modelProvider || model.provider === modelProvider)) ??
          (modelProvider
            ? (providers.accountModels() as any[]).find((model: any) => model.id === input.model)
            : undefined))
        : undefined;
      if (input.model && !requestedModel) {
        throw modelUnavailableError(
          input.model,
          modelProvider,
          providers.listModels(),
          providers.status().providers ?? [],
        );
      }
      const requestedProvider = input.provider ?? requestedModel?.provider ?? previous?.provider;
      if (input.provider && requestedModel && requestedModel.provider !== input.provider) {
        throw new AgentSettingsRefused(sourceText("error.agent.modelProviderMismatch"));
      }
      const confinedProvider = requestedProvider ?? (previous ? providerForAgent(previous) : undefined);
      const providerMove =
        (move === null || move === "next-turn" || move === "pool") &&
        previous !== undefined &&
        confinedProvider !== providerForAgent(previous);
      if (
        (input.access ?? (providerMove ? previous?.access : undefined)) === "workspace" &&
        confinedProvider !== undefined &&
        workspaceOnlyUnavailable(confinedProvider)
      ) {
        throw new AgentSettingsRefused(sourceText("error.agent.workspaceOnlyMacOnly"));
      }
      if (requestedProvider && previous && requestedProvider !== providerForAgent(previous)) {
        if (!input.model || !input.provider) {
          throw new Error("Changing provider requires an atomic provider and model selection.");
        }
        if (!queueWhileBusy) requireIdle(previous);
      }
      const previousAccount = previous ? agentProviderAccount(previous) : null;
      const requestedAccount =
        input.providerAccountId !== undefined
          ? agentProviderAccount({ providerAccountId: input.providerAccountId ?? undefined })
          : previous && requestedProvider !== providerForAgent(previous)
            ? null
            : previousAccount;
      if (
        requestedAccount &&
        input.providerAccountId !== undefined &&
        (!requestedProvider || !providers.hasProviderAccount(requestedProvider, requestedAccount))
      )
        throw new AgentSettingsRefused(
          sourceText("error.provider.accountNotFound", {
            provider: requestedProvider ? providerLabel(requestedProvider) : "",
          }),
        );
      if (previous && requestedAccount !== previousAccount && !queueWhileBusy) requireIdle(previous);
      return { previous, requestedModel, requestedProvider, previousAccount, requestedAccount };
    })();
    const accountChanged = previous !== undefined && requestedAccount !== previousAccount;
    const nextModelId = requestedModel?.id ?? previous?.model;
    const customAgentChanged = Boolean(
      previous &&
        requestedProvider === "acp" &&
        providerForAgent(previous) === "acp" &&
        nextModelId !== undefined &&
        customAgentIdOfModel(nextModelId) !== customAgentIdOfModel(previous.model),
    );
    const handoverNeeded = Boolean(
      previous &&
        requestedProvider &&
        (requestedProvider !== providerForAgent(previous) || accountChanged || customAgentChanged),
    );
    const runtimeFields =
      input.provider !== undefined ||
      input.model !== undefined ||
      input.reasoningEffort !== undefined ||
      input.providerAccountId !== undefined;
    const queueable = queueWhileBusy && previous !== undefined && !input.leaveUsageLimit;
    const runtimeOnly = Object.keys(input).every((key) => RUNTIME_UPDATE_KEYS.has(key));
    const providerBound = Object.keys(input).some((key) => PROVIDER_BOUND_UPDATE_KEYS.has(key));
    const pinnedAccountId = accountPin(
      input,
      move,
      initiatingAgentId,
      previous && requestedProvider
        ? {
            provider: requestedProvider,
            model: requestedModel?.id ?? previous.model,
            ...(requestedAccount ? { providerAccountId: requestedAccount } : {}),
          }
        : undefined,
    );
    const pin = pinnedAccountId === undefined ? {} : { pinnedAccountId };
    const queue = async (pendingRuntime: any) => {
      const agent = await updateStored({ agentId: input.agentId, pendingRuntime, ...pin }, initiatingAgentId);
      emit({ type: "agents-changed", agents: listAgents() });
      drain.scheduleDrain(input.agentId);
      return agent;
    };
    const queuedEffort = (effort: any, model = requestedModel) =>
      model && !model.supportedReasoningEfforts.includes(effort) ? model.defaultReasoningEffort : effort;
    if (
      queueable &&
      !providerBound &&
      previous &&
      requestedProvider &&
      runtimeFields &&
      handoverNeeded &&
      idleRefusal(previous)
    ) {
      await runCauseEffect(providers.ensureProvider(requestedProvider));
      if (input.provider || input.model) providers.requireProviderOn(requestedProvider);
      if (!runtimeOnly) await applyFieldsNow(input, initiatingAgentId);
      return await queue({
        provider: requestedProvider,
        model: requestedModel?.id ?? previous.model,
        reasoningEffort: queuedEffort(
          input.reasoningEffort ?? previous.pendingRuntime?.reasoningEffort ?? previous.reasoningEffort,
        ),
        ...(requestedAccount ? { providerAccountId: requestedAccount } : {}),
      });
    }
    const queued = previous?.pendingRuntime;
    if (
      queueable &&
      runtimeOnly &&
      queued &&
      !handoverNeeded &&
      input.provider === undefined &&
      input.providerAccountId === undefined &&
      (requestedModel ? requestedModel.provider === queued.provider : input.reasoningEffort !== undefined)
    ) {
      const queuedModel =
        requestedModel ??
        agentModels(queued).find((model: any) => model.provider === queued.provider && model.id === queued.model);
      return await queue({
        ...queued,
        ...(requestedModel ? { model: requestedModel.id } : {}),
        reasoningEffort: queuedEffort(input.reasoningEffort ?? queued.reasoningEffort, queuedModel),
      });
    }
    const wasHeld = !usageLimits.mayDrain(input.agentId);
    const captures: any[] = [];
    if (handoverNeeded && requestedProvider && previous) {
      await runCauseEffect(providers.ensureProvider(requestedProvider));
      const sessions = handedOverThreads(previous).flatMap((threadId: string) => db.listProviderSessions(threadId));
      for (const session of sessions.filter((one: any) => one.state === "active")) {
        trace.push(`readWorkSteps ${session.externalSessionId}`);
      }
      requireIdle(previous);
    }
    if (requestedProvider && (input.provider || input.model)) providers.requireProviderOn(requestedProvider);
    const previousChoice = previous ? agentModelChoice(previous) : undefined;
    const nextChoice =
      previous && requestedProvider
        ? {
            provider: requestedProvider,
            model: requestedModel?.id ?? previous.model,
            ...(requestedAccount ? { providerAccountId: requestedAccount } : {}),
          }
        : undefined;
    const moved = previousChoice && nextChoice && !sameAgentModelChoice(previousChoice, nextChoice);
    const leaving = Boolean(moved && input.leaveUsageLimit && (wasHeld || failingOver));
    const spentBalance =
      failingOver && previousChoice !== undefined && usageLimits.isSpent(usageLimitOf(previousChoice));
    const returnTo =
      leaving && previous && previousChoice
        ? (previous.usageLimitReturn ??
          (spentBalance
            ? null
            : {
                ...previousChoice,
                reasoningEffort: previous.reasoningEffort,
                ...(failingOver ? { cause: "provider-error" as const } : {}),
                ...(previous.fastMode ? { fastMode: true } : {}),
                ...(previous.fastMode && previous.ultrafast ? { ultrafast: true } : {}),
              }))
        : move === "pool"
          ? previous?.usageLimitReturn
          : undefined;
    const usageLimitReturn =
      returning || (returnTo && nextChoice && sameAgentModelChoice(returnTo, nextChoice))
        ? null
        : returnTo !== undefined || moved || input.leaveUsageLimit
          ? returnTo
          : returnWithChosenEffort(previous, input.reasoningEffort);
    const agent = await updateStored(
      {
        ...input,
        ...(requestedModel && !input.provider ? { provider: requestedModel.provider } : {}),
        ...(previous && (accountChanged || input.providerAccountId !== undefined)
          ? { providerAccountId: requestedAccount }
          : {}),
        ...(usageLimitReturn !== undefined ? { usageLimitReturn } : {}),
        ...(runtimeFields && (queueWhileBusy || handoverNeeded) ? { pendingRuntime: null } : {}),
        ...pin,
      },
      initiatingAgentId,
    );
    if (previous && !sameAgentBrowserProfile(agentBrowserProfile(previous), agentBrowserProfile(agent)))
      trace.push(`closeBrowserTabs ${agent.id}`);
    if (moved && (leaving || returning))
      appendModelSwitchMarker(
        agent,
        leaving
          ? failingOver
            ? "provider-error"
            : "usage-limit"
          : previous?.usageLimitReturn?.cause === "provider-error"
            ? "provider-error-ended"
            : "usage-limit-ended",
        previousChoice,
        leaving && spentBalance,
      );
    const profileChanged = standingProfileChanged(previous, agent, store.agentDefaults());
    const activeSession = store.activeProviderSession(agent.id);
    const providerChanged = handoverNeeded;
    if (previous && providerChanged) {
      for (const threadId of handedOverThreads(previous)) db.deactivateProviderSessions(threadId);
      for (const _ of captures) trace.push("saveWorkSteps");
    } else if (activeSession && (input.model || input.reasoningEffort)) {
      db.updateProviderSessionConfig(activeSession.id, activeSession.threadId, agent.model, agent.reasoningEffort);
    }
    if (previous?.pendingRuntime && !agent.pendingRuntime) drain.scheduleDrain(agent.id);
    if (profileChanged) {
      trace.push(`unloadAgentThreads ${agent.id}`);
      conversation.unloadAgentThreads(agent.id);
    }
    if (previous && lockEnforced(previous) && !lockEnforced(agent)) trace.push("answerGrantedRequests");
    emit({ type: "agents-changed", agents: listAgents() });
    if (
      providerChanged ||
      (previous &&
        agentTaskLimit(previous, AGENT_TASK_LIMIT_DEFAULT) !== agentTaskLimit(agent, AGENT_TASK_LIMIT_DEFAULT))
    ) {
      tasks.changed(agent.id);
      drain.scheduleDrain(agent.id);
    }
    const isHeld = !usageLimits.mayDrain(agent.id);
    if (providerChanged || wasHeld !== isHeld) emitRuntimeSnapshot();
    if (wasHeld && !isHeld) {
      drain.scheduleDrain(agent.id);
    } else if (!wasHeld && isHeld) {
      trace.push("settleHeldQueues");
    } else if (providerChanged && !isHeld) {
      drain.scheduleDrain(agent.id);
    } else if (isHeld && input.backupModels !== undefined) {
      drain.scheduleDrain(agent.id);
      emitRuntimeSnapshot();
    }
    return agent;
  };
  const applyFieldsNow = (input: any, initiatingAgentId: string | undefined) =>
    applyAgentUpdate(withoutRuntimeFields(input), initiatingAgentId);
  const modelChosen = (before: any, after: any) => {
    const chosen = (agent: any) => agent.pendingRuntime ?? agentModelChoice(agent);
    if (before && !sameAgentModelChoice(chosen(before), chosen(after)))
      usageLimits.chosen(after.id, usageLimitOf(chosen(after)));
  };
  const updateAgent = async (input: any, initiatingAgentId?: string, queueWhileBusy = true) => {
    const before = store.get(input.agentId);
    const agent = await applyAgentUpdate(withAccountModel(input), initiatingAgentId, null, queueWhileBusy);
    modelChosen(before, agent);
    return agent;
  };

  // ---- the agents ----
  for (const save of scenario.agents) {
    const created = await runCauseEffect(
      store.createAgent({ name: `Agent ${save}`, description: "", avatarSeed: "seed-1", avatarHue: null }),
    );
    ids[save] = created.id;
  }
  const order = Object.values(ids);
  const normalize = (value: any): any => {
    let text = JSON.stringify(value ?? null);
    text = text.split(folder).join("<root>");
    order.forEach((id, index) => {
      text = text.split(id).join(`<agent:${index + 1}>`);
    });
    text = text.replace(/[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}/g, "<uuid>");
    text = text.replace(/\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}\.\d{3}Z/g, "<time>");
    return JSON.parse(text);
  };
  const sessions = () =>
    order.flatMap((id) => {
      const threadId = store.get(id)?.threadId;
      return threadId
        ? db.listProviderSessions(threadId).map((session: any) => ({
            threadId: session.threadId,
            provider: session.provider,
            externalSessionId: session.externalSessionId,
            model: session.model,
            effort: session.effort,
            state: session.state,
          }))
        : [];
    });

  const steps: any[] = [];
  for (const step of scenario.steps) {
    events = [];
    trace = [];
    const agentId = ids[step.agent] ?? step.agent;
    const initiating = step.initiating ? (ids[step.initiating] ?? step.initiating) : undefined;
    let outcome: any;
    try {
      let result: any = null;
      switch (step.op) {
        case "update":
          result = await updateAgent({ agentId, ...step.input }, initiating, step.queue ?? true);
          break;
        case "apply":
          result = await applyAgentUpdate(
            { agentId, ...step.input },
            initiating,
            step.move ?? null,
            step.queue ?? false,
          );
          break;
        case "seed":
          result = await updateStored({ agentId, ...step.input });
          break;
        case "thread":
          result = store.ensureThreadIdNow(agentId);
          break;
        case "session":
          result = store.bindProviderSession(agentId, step.provider, step.external);
          break;
        case "busy": {
          const threadId = store.ensureThreadIdNow(agentId);
          db.appendConversationMessage({
            agentId,
            threadId,
            activeTurnId: step.turn,
            message: {
              id: `user-${step.turn}`,
              turnId: step.turn,
              author: "user",
              source: "user",
              text: "Work on it",
              createdAt: new Date().toISOString(),
              status: "completed",
            },
            eventType: "thread.message-appended",
          });
          result = db.readActiveTurnId(agentId, threadId);
          break;
        }
        case "reach":
          await runCauseEffect(usageLimits.reached(agentId, FAR_RESET, step.model ?? null));
          break;
        case "fail":
          usageLimits.failed(agentId, step.model ?? null, null, step.spent ?? false);
          break;
        case "complete":
          await runCauseEffect(usageLimits.completed(agentId, step.model ?? null));
          break;
      }
      outcome = { result: result === undefined ? null : clone(result) };
    } catch (error: any) {
      outcome = {
        error: { message: error instanceof Error ? error.message : String(error), reference: errorReference(error) },
      };
    }
    steps.push(
      normalize({
        ...step,
        agent: step.agent,
        ...outcome,
        events: events.map((event) => (event.type === "runtime-snapshot" ? { type: "runtime-snapshot" } : event)),
        agents: store.list(),
        sessions: sessions(),
        trace,
      }),
    );
  }
  await runCauseEffect(usageLimits.dispose());
  db.close?.();
  rmSync(folder, { recursive: true, force: true });
  return {
    name: scenario.name,
    off: scenario.off ?? [],
    ready: scenario.ready ?? [],
    accounts: scenario.accounts ?? {},
    agents: scenario.agents,
    steps,
  };
}
