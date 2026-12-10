// @vitest-environment node
// biome-ignore-all lint/plugin: JSON payloads cross the bridge as generic records.
// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: fixture data is plain JSON; the agent host double is partial.
// Makes the fixtures of the Tauri app's `projects` channels (crates/workflow-app/tests/projects/fixtures.json). The
// real Electron handlers (project-handlers.ts, bound with `registerIpcGroup` through `handleTrusted`, so errors carry
// Electron's reference) run over the real `ProjectService` (real database, real folders, the provider-use file) with
// an agent host double whose rules the Rust replay copies (`tests/projects_parity.rs`). Each step records the payload,
// the result or the error (text and reference), the project events sent while the call ran (`forwardProjectEvent`)
// and those sent just after it (`#settle`), and at the end the tables, the files and the agent host calls.
// Run with CODEBOT_WRITE_PROJECTS_FIXTURES=1 to write the file (Node 24). Without it the test checks it is current.
import { mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import type { AgentEvent, ConversationMessageSender } from "@codebot/contracts/ipc";
import { Effect } from "effect";
import { describe, expect, it, vi } from "vitest";
import { CodeBotDatabase } from "../../backend/codebot-database";
import type { ProjectServiceEvent } from "../../backend/projects/project-operations";
import { ProjectService } from "../../backend/projects/project-service";
import { isProtectedFolder } from "../agent-folders";
import { registerIpcGroup } from "../ipc/define-ipc-group";
import { projectIpcHandlers } from "../ipc/project-handlers";
import { createProjectProviderUseStore } from "../project-provider-use-store";

const { registrations } = vi.hoisted(() => ({
  registrations: new Map<string, (event: unknown, payload?: unknown) => unknown>(),
}));

vi.mock("electron", () => ({
  ipcMain: {
    handle(channel: string, listener: (event: unknown, payload?: unknown) => unknown) {
      registrations.set(channel, listener);
    },
  },
}));

// Ids made with `randomUUID` are counters (the Rust side makes real ones; the replay compares them by first appearance).
vi.mock("node:crypto", async (importOriginal) => {
  const original = await importOriginal<typeof import("node:crypto")>();
  let counter = 0;
  return { ...original, randomUUID: () => `uuid-${String(++counter).padStart(6, "0")}` };
});

/** `AgentLifecycleFailed` of agent-service.ts: the agent service fails with the error in `cause`. */
function lifecycleFailed(operation: string, message: string) {
  return { _tag: "AgentLifecycleFailed" as const, operation, cause: new Error(message) };
}

const FIXTURES = join(
  import.meta.dirname,
  "..",
  "..",
  "..",
  "crates",
  "workflow-app",
  "tests",
  "projects",
  "fixtures.json",
);
const TRUSTED = { senderFrame: { url: "codebot-app://app/index.html" }, sender: { id: 1 } };
const ROOT = "<root>";

// biome-ignore lint/suspicious/noExplicitAny: recorder
type Json = any;
type Emitted = { channel: string; payload: Json };
type Step =
  | { kind: "clock"; now: string }
  | { kind: "mkdir"; path: string }
  | { kind: "write"; path: string; text: string }
  | { kind: "sql"; sql: string; params: (string | number | null)[] }
  | { kind: "sender"; sender: ConversationMessageSender | null }
  | { kind: "attention"; threadIds: string[] }
  | { kind: "unread"; threadId: string; count: number }
  | { kind: "taskState"; agentId: string; taskId: string; state: string; closed: boolean }
  | { kind: "makeAgent"; input: Json }
  | { kind: "dropAgent"; agentId: string }
  | { kind: "clearTasks"; agentId: string }
  | { kind: "start"; events: Emitted[]; after: Emitted[] }
  | { kind: "restart" }
  | { kind: "agentEvent"; event: Json; events: Emitted[]; after: Emitted[] }
  | { kind: "taskRead"; agentId: string; taskId: string; unreadCount: number; events: Emitted[]; after: Emitted[] }
  | {
      kind: "call";
      channel: string;
      payload: Json;
      result?: Json;
      error?: { message: string; reference: string | null };
      events: Emitted[];
      after: Emitted[];
    }
  | { kind: "dump"; tables: Record<string, Json[]>; files: Record<string, string | null>; calls: Json[] };

const DUMPS: Record<string, string> = {
  cb_projects: "SELECT * FROM cb_projects ORDER BY created_at, project_id",
  cb_project_chats: "SELECT * FROM cb_project_chats ORDER BY thread_id",
  orchestration_events:
    "SELECT event_id, command_id, aggregate_type, aggregate_id, event_type, occurred_at, payload_json FROM orchestration_events WHERE aggregate_type IN ('project', 'projects', 'project-chat') ORDER BY sequence",
  orchestration_command_receipts:
    "SELECT command_id, accepted_at, result_json FROM orchestration_command_receipts WHERE command_id IN (SELECT command_id FROM orchestration_events WHERE aggregate_type IN ('project', 'projects', 'project-chat')) ORDER BY rowid",
};

const json = <T>(value: T): T => JSON.parse(JSON.stringify(value ?? null));
const nextTick = () => new Promise<void>((resolve) => setImmediate(resolve));

/**
 * The agent service as the project service sees it. `tests/projects_parity.rs` has the same double: agents in memory,
 * a folder per agent, tasks with a thread row each, and every call written down.
 */
class AgentHost {
  readonly agents: Json[] = [];
  readonly calls: Json[] = [];
  readonly tasks = new Map<string, Json[]>();
  readonly listeners = {
    event: new Set<(event: AgentEvent) => void>(),
    taskRead: new Set<(...args: Json[]) => void>(),
  };
  attention = new Set<string>();
  readonly unread = new Map<string, number>();
  next = 0;
  nextTask = 0;
  readonly root: string;
  readonly database: CodeBotDatabase;

  constructor(root: string, database: CodeBotDatabase) {
    this.root = root;
    this.database = database;
  }

  get sharedRoot(): string {
    return join(this.root, "CodeBot", "Shared");
  }

  record(call: Json): void {
    this.calls.push(json(call));
  }

  make(input: Json): Json {
    this.next += 1;
    const workspacePath = join(this.root, "agents", `agent-${this.next}`);
    mkdirSync(workspacePath, { recursive: true });
    const agent = {
      id: `agent-${this.next}`,
      name: input.name,
      title: input.role ?? "",
      provider: input.provider ?? "codex",
      model: input.model ?? "model-1",
      reasoningEffort: input.reasoningEffort ?? "medium",
      workspacePath,
      avatarSeed: "seed",
      avatarHue: null,
      avatarColor: null,
      ...(input.projectId === undefined ? {} : { projectId: input.projectId }),
    };
    this.agents.push(agent);
    return agent;
  }

  emit(event: Json): void {
    for (const listener of this.listeners.event) listener(event);
  }

  host() {
    return {
      sharedRoot: this.sharedRoot,
      listAgents: () => this.agents.map((agent) => ({ ...agent })),
      createProjectAgent: (input: Json) =>
        Effect.suspend(() => {
          this.record({ call: "createProjectAgent", input });
          if (input.name === "Refused")
            return Effect.fail(lifecycleFailed("create agent", "The agent limit is reached."));
          return Effect.succeed({ ...this.make(input) });
        }),
      updateAgent: (input: Json) =>
        Effect.suspend(() => {
          this.record({ call: "updateAgent", input });
          const agent = this.agents.find((candidate) => candidate.id === input.agentId);
          if (!agent) return Effect.fail(lifecycleFailed("update agent", `Agent ${input.agentId} was not found.`));
          for (const [key, value] of Object.entries(input)) if (key !== "agentId") agent[key] = value;
          return Effect.succeed({ ...agent });
        }),
      deleteAgent: (agentId: string) =>
        Effect.sync(() => {
          this.record({ call: "deleteAgent", agentId });
          const at = this.agents.findIndex((agent) => agent.id === agentId);
          if (at >= 0) this.agents.splice(at, 1);
        }),
      agentProjectChanged: (agentIds: readonly string[]) => this.record({ call: "agentProjectChanged", agentIds }),
      startTask: (input: Json, sender: Json) =>
        Effect.suspend(() => {
          this.record({ call: "startTask", input, sender: sender ?? null });
          if (input.text === "refuse") return Effect.fail(lifecycleFailed("start task", "The agent is busy."));
          this.nextTask += 1;
          const now = new Date().toISOString();
          const task = {
            id: `task-${this.nextTask}`,
            agentId: input.agentId,
            threadId: `thread-${this.nextTask}`,
            title: input.text.slice(0, 40),
            state: "running",
            hold: null,
            closedAt: null,
            routineId: null,
            createdAt: now,
            updatedAt: now,
          };
          const connection = this.database.connection;
          connection
            .prepare(
              "INSERT INTO projection_threads (thread_id, agent_id, title, active_turn_id, created_at, updated_at, last_event_sequence) VALUES (?, ?, ?, NULL, ?, ?, 0)",
            )
            .run(task.threadId, task.agentId, task.title, now, now);
          connection
            .prepare(
              "INSERT INTO projection_agent_threads (thread_id, agent_id, legacy_task_id, origin, title, title_source, outcome, error, created_at, updated_at, archived_at, last_event_sequence) VALUES (?, ?, ?, 'user', ?, 'auto', NULL, NULL, ?, ?, NULL, 0)",
            )
            .run(task.threadId, task.agentId, task.id, task.title, now, now);
          const tasks = this.tasks.get(task.agentId) ?? [];
          tasks.push(task);
          this.tasks.set(task.agentId, tasks);
          this.emit({ type: "agent-tasks-changed", snapshot: { agentId: task.agentId, tasks: json(tasks) } });
          return Effect.succeed({ ...task });
        }),
      listTasks: (agentId: string) => ({ agentId, tasks: json(this.tasks.get(agentId) ?? []) }),
      closeTask: (input: Json) => Effect.sync(() => this.record({ call: "closeTask", input })),
      reopenTask: (input: Json) => Effect.sync(() => this.record({ call: "reopenTask", input })),
      taskReadStates: (memberId: string, threadIds: readonly string[]) => {
        this.record({ call: "taskReadStates", memberId, threadIds });
        const states = new Map<string, Json>();
        for (const threadId of threadIds) {
          const count = this.unread.get(threadId);
          if (count !== undefined) states.set(threadId, { threadId, memberId, unreadCount: count });
        }
        return states;
      },
      attentionThreadIds: () => new Set(this.attention),
      on: (name: "event" | "taskRead", listener: Json) => this.listeners[name].add(listener),
      off: (name: "event" | "taskRead", listener: Json) => this.listeners[name].delete(listener),
      setProjectProvidersOn: (providers: ReadonlySet<string>) =>
        Effect.sync(() => this.record({ call: "setProjectProvidersOn", providers: [...providers].sort() })),
      providerGloballyOn: (provider: string) => provider !== "claude",
    };
  }
}

class Recorder {
  readonly steps: Step[] = [];
  readonly root: string;
  readonly userData: string;
  readonly database: CodeBotDatabase;
  readonly agents: AgentHost;
  sender: ConversationMessageSender | null = null;
  service: ProjectService | null = null;
  providerUse: ReturnType<typeof createProjectProviderUseStore> | null = null;
  emitted: Emitted[] = [];

  constructor(root: string, database: CodeBotDatabase) {
    this.root = root;
    this.userData = join(root, "user-data");
    this.database = database;
    this.agents = new AgentHost(root, database);
  }

  real(value: Json): Json {
    return JSON.parse(JSON.stringify(value ?? null).replaceAll(ROOT, this.root.replaceAll("\\", "\\\\")));
  }

  rooted(value: Json): Json {
    return JSON.parse(JSON.stringify(value ?? null).replaceAll(this.root, ROOT));
  }

  forward(event: ProjectServiceEvent): void {
    if (event.type === "projects-changed")
      this.emitted.push({
        channel: "projects:changed",
        payload: this.rooted({ serverId: "local", projectId: event.projectId, projects: event.projects }),
      });
    else if (event.type === "chats-changed")
      this.emitted.push({
        channel: "projects:chats-changed",
        payload: this.rooted({
          serverId: "local",
          projectId: event.projectId,
          chats: event.chats,
          removedTaskIds: event.removedTaskIds,
        }),
      });
    else
      this.emitted.push({
        channel: "projects:activity-changed",
        payload: this.rooted({ serverId: "local", activity: event.activity }),
      });
  }

  async later(): Promise<Emitted[]> {
    await nextTick();
    await nextTick();
    return this.emitted.splice(0);
  }

  build(): ProjectService {
    this.providerUse = createProjectProviderUseStore(join(this.userData, "codebot-project-provider-use-v1.json"));
    const service = new ProjectService({
      database: this.database,
      agents: this.agents.host() as never,
      providerUse: this.providerUse,
      readerId: () => this.sender?.id ?? null,
      isProtectedFolder: (path) => isProtectedFolder(path, [], this.agents.sharedRoot, this.userData),
      rustRules: null,
    });
    service.subscribe((event) => this.forward(event));
    registrations.clear();
    registerIpcGroup(
      "projects",
      projectIpcHandlers({
        projects: service,
        remoteServers: { supportsCapability: () => false, request: () => Effect.die("no remote servers") },
        sender: () => this.sender ?? undefined,
        getMainWindow: () => null,
        translate: (() => "") as never,
      }).projects,
    );
    this.service = service;
    return service;
  }

  async start(): Promise<void> {
    const service = this.service ?? this.build();
    // application-services.ts loads the file before it makes the project service.
    if (this.providerUse) await Effect.runPromise(this.providerUse.load());
    this.emitted.length = 0;
    await Effect.runPromise(service.start());
    const events = this.emitted.splice(0);
    this.steps.push({ kind: "start", events, after: await this.later() });
  }

  async restart(): Promise<void> {
    this.service?.stop();
    this.service = null;
    this.steps.push({ kind: "restart" });
    this.build();
    await this.start();
  }

  clock(now: string): void {
    vi.setSystemTime(new Date(now));
    this.steps.push({ kind: "clock", now });
  }

  mkdir(path: string): void {
    mkdirSync(this.real(path), { recursive: true });
    this.steps.push({ kind: "mkdir", path });
  }

  write(path: string, text: string): void {
    writeFileSync(this.real(path), text);
    this.steps.push({ kind: "write", path, text });
  }

  sql(sql: string, ...params: (string | number | null)[]): void {
    this.database.connection.prepare(sql).run(...params);
    this.steps.push({ kind: "sql", sql, params });
  }

  setSender(sender: ConversationMessageSender | null): void {
    this.sender = sender;
    this.steps.push({ kind: "sender", sender });
  }

  setAttention(threadIds: string[]): void {
    this.agents.attention = new Set(threadIds);
    this.steps.push({ kind: "attention", threadIds });
  }

  setUnread(threadId: string, count: number): void {
    this.agents.unread.set(threadId, count);
    this.steps.push({ kind: "unread", threadId, count });
  }

  setTaskState(agentId: string, taskId: string, state: string, closed: boolean): void {
    const task = (this.agents.tasks.get(agentId) ?? []).find((candidate) => candidate.id === taskId);
    if (!task) throw new Error(`No task ${taskId}.`);
    task.state = state;
    task.closedAt = closed ? new Date().toISOString() : null;
    this.steps.push({ kind: "taskState", agentId, taskId, state, closed });
  }

  makeAgent(input: Json): void {
    this.agents.make(input);
    this.steps.push({ kind: "makeAgent", input });
  }

  dropAgent(agentId: string): void {
    const at = this.agents.agents.findIndex((agent) => agent.id === agentId);
    if (at >= 0) this.agents.agents.splice(at, 1);
    this.steps.push({ kind: "dropAgent", agentId });
  }

  clearTasks(agentId: string): void {
    this.agents.tasks.set(agentId, []);
    this.steps.push({ kind: "clearTasks", agentId });
  }

  async agentEvent(event: Json): Promise<void> {
    this.emitted.length = 0;
    this.agents.emit(event);
    const events = this.emitted.splice(0);
    this.steps.push({ kind: "agentEvent", event, events, after: await this.later() });
  }

  async taskRead(agentId: string, taskId: string, unreadCount: number): Promise<void> {
    this.emitted.length = 0;
    for (const listener of this.agents.listeners.taskRead) listener(agentId, taskId, unreadCount);
    const events = this.emitted.splice(0);
    this.steps.push({ kind: "taskRead", agentId, taskId, unreadCount, events, after: await this.later() });
  }

  async call(channel: string, payload: Json): Promise<Json> {
    const listener = registrations.get(channel);
    if (!listener) throw new Error(`No handler for ${channel}.`);
    this.emitted.length = 0;
    try {
      const result = json(await listener(TRUSTED, this.real(payload)));
      const events = this.emitted.splice(0);
      this.steps.push({
        kind: "call",
        channel,
        payload,
        result: this.rooted(result),
        events,
        after: await this.later(),
      });
      return result;
    } catch (error) {
      if (!(error instanceof Error))
        throw new Error(`${channel} threw ${String(error)} for ${JSON.stringify(payload)}`, { cause: error });
      const reference = /^Error\[ref:(.+)\]$/u.exec(error.name)?.[1] ?? null;
      const events = this.emitted.splice(0);
      this.steps.push({
        kind: "call",
        channel,
        payload,
        error: { message: this.rooted(error.message), reference },
        events,
        after: await this.later(),
      });
      return undefined;
    }
  }

  /** A call whose answer the scenario uses: a failure stops the recording with the recorded error. */
  async must(channel: string, payload: Json): Promise<Json> {
    const result = await this.call(channel, payload);
    if (result === undefined) throw new Error(`${channel} failed: ${JSON.stringify(this.steps.at(-1))}`);
    return result;
  }

  dump(files: string[]): void {
    const tables: Record<string, Json[]> = {};
    for (const [table, query] of Object.entries(DUMPS))
      tables[table] = this.rooted(json(this.database.connection.prepare(query).all()));
    const texts: Record<string, string | null> = {};
    for (const path of files) {
      try {
        texts[path] = this.rooted(readFileSync(this.real(path), "utf8"));
      } catch {
        texts[path] = null;
      }
    }
    this.steps.push({ kind: "dump", tables, files: texts, calls: this.rooted(this.agents.calls.splice(0)) });
  }
}

const local = (payload?: Json) => (payload === undefined ? { serverId: "local" } : { serverId: "local", payload });
const at = (clock: string) => `2026-11-01T${clock}.000Z`;
const PROVIDER_FILE = `${ROOT}/user-data/codebot-project-provider-use-v1.json`;

async function scenario(r: Recorder): Promise<void> {
  const main = `${ROOT}/work/main`;
  const inner = `${ROOT}/work/main/inner`;
  const extra = `${ROOT}/work/extra`;
  const outside = `${ROOT}/outside`;
  const missing = `${ROOT}/missing`;
  const inData = `${ROOT}/user-data/inside`;
  r.clock(at("09:00:00"));
  for (const path of [inner, `${extra}/sub`, `${outside}/sub`, inData, `${ROOT}/CodeBot/Shared`]) r.mkdir(path);
  await r.start();

  // Boot reads and request checks.
  await r.call("projects:list", local());
  await r.call("projects:list-activity", local(null));
  await r.call("projects:list", 5);
  await r.call("projects:list", {});
  await r.call("projects:list", { serverId: "x".repeat(129) });
  await r.call("projects:get", local(""));
  await r.call("projects:get", local("project-missing"));
  await r.call("projects:get", { serverId: "local" });
  await r.call("projects:archive", local("x".repeat(129)));
  await r.call("projects:delete", local(7));

  // Creation refusals.
  await r.call("projects:create", local(null));
  await r.call("projects:create", local({ name: "  ", mainFolder: main }));
  await r.call("projects:create", local({ name: "x".repeat(81), mainFolder: main }));
  await r.call("projects:create", local({ name: "X", mainFolder: "" }));
  await r.call("projects:create", local({ name: "X", mainFolder: main, additionalFolders: "a" }));
  await r.call("projects:create", local({ name: "X", mainFolder: main, color: "red" }));
  await r.call("projects:create", local({ name: "X", mainFolder: main, accessLevel: "wide" }));
  await r.call("projects:create", local({ name: "X", mainFolder: main, replyRule: 5 }));
  await r.call("projects:create", local({ name: "X", mainFolder: main, defaultRuntime: { provider: "codex" } }));
  await r.call("projects:create", local({ name: "X", mainFolder: main, agents: [{ name: " " }] }));
  await r.call("projects:create", local({ name: "X", mainFolder: missing }));
  await r.call("projects:create", local({ name: "X", mainFolder: inData }));
  await r.call("projects:create", local({ name: "X", mainFolder: `${ROOT}/user-data` }));
  await r.call("projects:create", local({ name: "X", mainFolder: `${ROOT}/CodeBot/Shared` }));

  // Alpha: folders, rules, two agents (one with instructions and a runtime).
  r.clock(at("09:01:00"));
  r.setSender({ id: "member-1", name: "Ada", kind: "user" } as never);
  const alpha = await r.must(
    "projects:create",
    local({
      name: "  Alpha ",
      mainFolder: main,
      additionalFolders: [`${extra}/sub`, extra, inner, missing, inData, extra],
      accessLevel: "open",
      color: "#336699",
      replyRule: "   ",
      instructions: "Be brief.",
      defaultRuntime: { provider: "codex", model: "gpt-5", reasoningEffort: "high" },
      agents: [
        { name: " Ann ", role: " lead ", instructions: "Plan first." },
        { name: "Bob", role: "", runtime: { provider: "claude", model: "opus", reasoningEffort: "low" } },
      ],
    }),
  );
  const alphaId: string = alpha.project.id;
  const [ann, bob] = alpha.project.agentIds as [string, string];
  r.setSender(null);
  r.clock(at("09:02:00"));
  const gamma = await r.must("projects:create", local({ name: "Gamma", mainFolder: outside }));
  const gammaId: string = gamma.project.id;
  await r.call("projects:list", local());
  await r.call("projects:get", local(alphaId));
  await r.call("projects:list-activity", local());

  // Updates.
  r.clock(at("09:03:00"));
  await r.call("projects:update", local({ projectId: alphaId }));
  await r.call("projects:update", local({ projectId: alphaId, name: " " }));
  await r.call("projects:update", local({ projectId: alphaId, color: "#zzzzzz" }));
  await r.call("projects:update", local({ projectId: alphaId, instructions: "y".repeat(32001) }));
  await r.call(
    "projects:update",
    local({ projectId: alphaId, name: " Beta ", accessLevel: "normal", replyRule: "Reply short.", mainFolder: extra }),
  );
  await r.call("projects:update", local({ projectId: alphaId, mainFolder: main, replyRule: null, color: null }));
  await r.call("projects:update", local({ projectId: alphaId, defaultRuntime: null, instructions: "" }));
  await r.call("projects:update", local({ projectId: alphaId, mainFolder: missing }));
  await r.call("projects:update", local({ projectId: "project-missing", name: "Z" }));

  // Provider use.
  r.clock(at("09:04:00"));
  await r.call("projects:set-provider-use", local({ projectId: alphaId }));
  await r.call(
    "projects:set-provider-use",
    local({ projectId: alphaId, providerUse: { providers: { acp: "on" }, offAccounts: {} } }),
  );
  await r.call(
    "projects:set-provider-use",
    local({
      projectId: alphaId,
      providerUse: { providers: { codex: "off", claude: "on" }, offAccounts: { codex: ["a1", "a1", "b2"] } },
    }),
  );
  await r.call(
    "projects:set-provider-use",
    local({ projectId: gammaId, providerUse: { providers: { gemini: "on" }, offAccounts: {} } }),
  );
  await r.call(
    "projects:set-provider-use",
    local({ projectId: alphaId, providerUse: { providers: {}, offAccounts: {} } }),
  );
  await r.call(
    "projects:set-provider-use",
    local({ projectId: alphaId, providerUse: { providers: { claude: "off" }, offAccounts: {} } }),
  );
  await r.call("projects:get", local(alphaId));
  r.dump([PROVIDER_FILE]);

  // Folders.
  r.clock(at("09:05:00"));
  await r.call("projects:add-folder", local({ projectId: alphaId }));
  await r.call("projects:add-folder", local({ projectId: alphaId, path: outside }));
  await r.call("projects:add-folder", local({ projectId: alphaId, path: `${outside}/sub` }));
  await r.call("projects:add-folder", local({ projectId: alphaId, path: missing }));
  await r.call("projects:add-folder", local({ projectId: alphaId, path: inData }));
  await r.call("projects:add-folder", local({ projectId: alphaId, path: `${ROOT}/work` }));
  await r.call("projects:remove-folder", local({ projectId: alphaId, path: main }));
  await r.call("projects:remove-folder", local({ projectId: alphaId, path: missing }));

  // Agents.
  r.clock(at("09:06:00"));
  await r.call("projects:set-agent-workspace", local({ projectId: alphaId, agentId: ann, path: `${ROOT}/agents` }));
  await r.call("projects:set-agent-workspace", local({ projectId: alphaId, agentId: ann, path: inner }));
  await r.call("projects:set-agent-workspace", local({ projectId: alphaId, agentId: bob, path: main }));
  await r.call("projects:set-agent-workspace", local({ projectId: alphaId, agentId: ann, path: missing }));
  await r.call("projects:set-agent-workspace", local({ projectId: alphaId, agentId: ann, path: null }));
  await r.call("projects:set-agent-workspace", local({ projectId: alphaId, agentId: ann }));
  await r.call("projects:remove-folder", local({ projectId: alphaId, path: outside }));
  await r.call("projects:create-agent", local({ projectId: alphaId, name: " ", role: "" }));
  await r.call("projects:create-agent", local({ projectId: alphaId, name: "Refused", role: "" }));
  const cyProject = await r.must(
    "projects:create-agent",
    local({ projectId: alphaId, name: " Cy ", role: " helper ", instructions: "Help.\n" }),
  );
  const cy: string = cyProject.project.agentIds.at(-1);
  await r.call("projects:update-agent", local({ projectId: alphaId, agentId: cy }));
  await r.call("projects:update-agent", local({ projectId: alphaId, agentId: cy, name: " Cyd ", role: " helper 2 " }));
  await r.call("projects:update-agent", local({ projectId: alphaId, agentId: cy, instructions: "Help more." }));
  await r.call(
    "projects:update-agent",
    local({ projectId: alphaId, agentId: cy, runtime: { provider: "claude", model: "opus", reasoningEffort: "low" } }),
  );
  await r.call(
    "projects:update-agent",
    local({ projectId: alphaId, agentId: cy, runtime: { provider: "codex", model: "gpt-5", reasoningEffort: "high" } }),
  );
  await r.call("projects:update-agent", local({ projectId: alphaId, agentId: "agent-404", name: "No" }));
  const lone: string = gamma.project.agentIds[0];
  await r.call("projects:add-agent", local({ projectId: alphaId, agentId: lone }));
  r.makeAgent({ name: "Dee" });
  await r.call("projects:add-agent", local({ projectId: alphaId, agentId: "agent-6" }));
  await r.call("projects:add-agent", local({ projectId: alphaId, agentId: "agent-6" }));
  await r.call("projects:add-agent", local({ projectId: gammaId, agentId: bob }));
  await r.call("projects:remove-agent", local({ projectId: gammaId, agentId: bob }));
  await r.call("projects:add-agent", local({ projectId: alphaId, agentId: bob }));
  await r.call("projects:remove-agent", local({ projectId: alphaId, agentId: "agent-6" }));
  await r.call("projects:remove-agent", local({ projectId: alphaId, agentId: "agent-404" }));
  await r.call("projects:get", local(alphaId));
  r.dump([PROVIDER_FILE, `${ROOT}/agents/agent-1/AGENTS.md`, `${ROOT}/agents/agent-5/AGENTS.md`]);

  // Chats.
  r.clock(at("10:00:00"));
  r.setSender({ id: "member-1", name: "Ada", kind: "user" } as never);
  await r.call("projects:start-chat", local({ projectId: alphaId, agentId: ann }));
  await r.call("projects:start-chat", local({ projectId: alphaId, agentId: "agent-404", text: "hi" }));
  await r.call("projects:start-chat", local({ projectId: alphaId, agentId: ann, text: "refuse" }));
  await r.call(
    "projects:start-chat",
    local({
      projectId: alphaId,
      agentId: ann,
      text: "hi",
      runtime: { provider: "claude", model: "opus", reasoningEffort: "low" },
    }),
  );
  const first = await r.must(
    "projects:start-chat",
    local({ projectId: alphaId, agentId: ann, text: "Plan the launch" }),
  );
  r.clock(at("10:01:00"));
  await r.call(
    "projects:start-chat",
    local({
      projectId: alphaId,
      agentId: ann,
      text: "Bad account",
      runtime: { provider: "codex", model: "gpt-5", reasoningEffort: "high", providerAccountId: "acct-1" },
    }),
  );
  const second = await r.must(
    "projects:start-chat",
    local({
      projectId: alphaId,
      agentId: ann,
      text: "Write the notes",
      clientMessageId: "client-1",
      runtime: { provider: "codex", model: "gpt-5", reasoningEffort: "high", providerAccountId: "a0123456789abcdef" },
    }),
  );
  r.clock(at("10:02:00"));
  const third = await r.must(
    "projects:start-chat",
    local({ projectId: alphaId, agentId: bob, text: "Check the build" }),
  );
  r.setSender(null);
  for (const [id, thread, text, ordinal] of [
    ["m1", "thread-1", "The launch plan has five steps.", 1],
    ["m2", "thread-1", "Step one: write the notes.", 2],
    ["m3", "thread-2", "Notes about the LAUNCH 100% done_ok", 1],
    ["m4", "thread-3", "Nothing here", 1],
  ] as const)
    r.sql(
      "INSERT INTO projection_thread_messages (thread_id, message_id, turn_id, author, status, item_type, created_at, ordinal, message_json, last_event_sequence) VALUES (?, ?, NULL, 'assistant', 'completed', NULL, ?, ?, ?, 0)",
      thread,
      id,
      at(`10:0${ordinal}:30`),
      ordinal,
      JSON.stringify({ id, text }),
    );
  await r.call("projects:list-chats", local({ projectId: alphaId }));
  await r.call("projects:list-chats", local({ projectId: alphaId, limit: 0 }));
  await r.call("projects:list-chats", local({ projectId: alphaId, archived: "maybe" }));
  await r.call("projects:list-chats", local({ projectId: alphaId, cursor: "not-a-cursor" }));
  const page = await r.must("projects:list-chats", local({ projectId: alphaId, limit: 2 }));
  await r.call("projects:list-chats", local({ projectId: alphaId, limit: 2, cursor: page.nextCursor }));
  await r.call("projects:list-chats", local({ projectId: gammaId }));
  await r.call("projects:get-chat", local({ agentId: ann, taskId: first.taskId }));
  await r.call("projects:get-chat", local({ agentId: ann, taskId: "task-404" }));
  await r.call("projects:get-chat", local({ agentId: "", taskId: "x" }));
  await r.call("projects:search-chats", local({ query: "   " }));
  await r.call("projects:search-chats", local({ query: "launch" }));
  await r.call("projects:search-chats", local({ query: "LAUNCH  plan", projectId: alphaId }));
  await r.call("projects:search-chats", local({ query: "100%" }));
  await r.call("projects:search-chats", local({ query: "done_ok", limit: 1 }));
  await r.call("projects:search-chats", local({ query: "launch", projectId: gammaId }));

  // Chat settings.
  r.clock(at("10:05:00"));
  await r.call("projects:set-chat-pinned", local({ agentId: bob, taskId: third.taskId, pinned: "yes" }));
  await r.call("projects:set-chat-pinned", local({ agentId: bob, taskId: third.taskId, pinned: true }));
  await r.call("projects:set-chat-archived", local({ agentId: ann, taskId: first.taskId, archived: true }));
  await r.call("projects:list-chats", local({ projectId: alphaId }));
  await r.call("projects:list-chats", local({ projectId: alphaId, archived: "only" }));
  await r.call("projects:list-chats", local({ projectId: alphaId, archived: "include" }));
  await r.call("projects:set-chat-archived", local({ agentId: ann, taskId: first.taskId, archived: false }));
  await r.call(
    "projects:set-chat-runtime",
    local({
      agentId: ann,
      taskId: second.taskId,
      runtime: { provider: "claude", model: "opus", reasoningEffort: "low" },
    }),
  );
  await r.call(
    "projects:set-chat-runtime",
    local({
      agentId: ann,
      taskId: second.taskId,
      runtime: { provider: "codex", model: "gpt-5-mini", reasoningEffort: "low" },
    }),
  );
  await r.call("projects:set-chat-runtime", local({ agentId: ann, taskId: second.taskId, runtime: null }));
  await r.call("projects:set-chat-pinned", local({ agentId: ann, taskId: "task-404", pinned: true }));

  // Agent events.
  r.clock(at("10:10:00"));
  r.setAttention(["thread-2"]);
  await r.agentEvent({ type: "prompt", agentId: ann, taskId: second.taskId });
  await r.agentEvent({ type: "routines-changed" });
  r.setTaskState(ann, first.taskId, "idle", false);
  await r.agentEvent({
    type: "thread-turn-completed",
    agentId: ann,
    taskId: first.taskId,
    turn: { status: "completed" },
  });
  r.setTaskState(bob, third.taskId, "idle", false);
  await r.agentEvent({ type: "thread-turn-completed", agentId: bob, taskId: third.taskId, turn: { status: "failed" } });
  await r.call("projects:list-activity", local());
  r.setSender({ id: "member-1", name: "Ada", kind: "user" } as never);
  r.setUnread("thread-1", 0);
  r.setUnread("thread-2", 3);
  await r.taskRead(ann, first.taskId, 0);
  await r.taskRead(ann, second.taskId, 3);
  await r.taskRead(ann, "task-404", 0);
  await r.call("projects:list-chats", local({ projectId: alphaId }));
  r.setAttention([]);
  await r.agentEvent({ type: "agent-input-resolved", agentId: ann, taskId: second.taskId });
  r.setTaskState(ann, second.taskId, "queued", false);
  await r.agentEvent({
    type: "agent-tasks-changed",
    snapshot: { agentId: ann, tasks: json(r.agents.tasks.get(ann) ?? []) },
  });
  r.clearTasks(bob);
  r.sql("DELETE FROM projection_agent_threads WHERE thread_id = ?", "thread-3");
  await r.agentEvent({ type: "agent-tasks-changed", snapshot: { agentId: bob, tasks: [] } });
  await r.agentEvent({ type: "agents-changed", agents: [] });
  await r.call("projects:list-activity", local());
  r.dump([]);

  // Archive, restore, delete.
  r.clock(at("11:00:00"));
  await r.call("projects:archive", local(alphaId));
  await r.call("projects:archive", local(alphaId));
  await r.call("projects:update", local({ projectId: alphaId, name: "Z" }));
  await r.call("projects:add-folder", local({ projectId: alphaId, path: outside }));
  await r.call("projects:start-chat", local({ projectId: alphaId, agentId: ann, text: "hi" }));
  await r.call("projects:list-chats", local({ projectId: alphaId }));
  await r.call("projects:restore", local(alphaId));
  await r.call("projects:restore", local(alphaId));

  // A restart with an agent gone from the agent list: `reconcile` drops it from the project.
  r.clock(at("12:00:00"));
  r.dropAgent(bob);
  await r.restart();
  await r.call("projects:get", local(alphaId));
  await r.call("projects:list-chats", local({ projectId: alphaId, archived: "include" }));

  r.clock(at("12:30:00"));
  await r.call("projects:delete", local(gammaId));
  await r.call("projects:delete", local(gammaId));
  await r.call("projects:delete", local(alphaId));
  await r.call("projects:list", local());
  await r.call("projects:list-activity", local());
  r.dump([PROVIDER_FILE]);
}

async function record(): Promise<Step[]> {
  const root = realpathSync(mkdtempSync(join(tmpdir(), "codebot-projects-")));
  const database = new CodeBotDatabase(join(root, "user-data"));
  await Effect.runPromise(database.initialize());
  const recorder = new Recorder(root, database);
  try {
    await scenario(recorder);
  } finally {
    recorder.service?.stop();
    database.close();
    rmSync(root, { recursive: true, force: true });
  }
  return recorder.steps;
}

describe("project channel parity fixtures", () => {
  it("records the Electron answers", async () => {
    vi.useFakeTimers({ toFake: ["Date"] });
    let steps: Step[];
    try {
      steps = await record();
    } finally {
      vi.useRealTimers();
    }
    const text = `${JSON.stringify({ steps }, null, 1)}\n`;
    if (process.env.CODEBOT_WRITE_PROJECTS_FIXTURES === "1") {
      mkdirSync(join(FIXTURES, ".."), { recursive: true });
      writeFileSync(FIXTURES, text);
      return;
    }
    expect(JSON.parse(readFileSync(FIXTURES, "utf8"))).toEqual(JSON.parse(text));
  }, 60_000);
});
