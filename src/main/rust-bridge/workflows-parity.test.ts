// @vitest-environment node
// biome-ignore-all lint/plugin: JSON payloads cross the bridge as generic records.
// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: fixture data is plain JSON; the service doubles are partial.
// Makes the fixtures of the Tauri app's `workflows` channels (crates/workflow-app/tests/workflows/fixtures.json). The
// real Electron handlers (workflow-handlers.ts, bound with `registerIpcGroup` through `handleTrusted`, so errors carry
// Electron's reference) run over the real `createWorkflows` (real `WorkflowStore`, `WorkflowRunStore`,
// `WorkflowGitHubStore` on a real database) and the real workflow folders (`WorkflowFoldersStore` and
// `WorkflowFoldersService`), with doubles for the other services whose rules the Rust replay copies
// (`tests/workflows_parity.rs`). Each step records the payload, the result or the error (text and reference) and what
// the doubles saw while the call ran (agent events, routine timer, GitHub watch list, mailbox and host calls); at the
// end, the tables and the folders file.
// Run with CODEBOT_WRITE_WORKFLOWS_FIXTURES=1 to write the file (Node 24). Without it the test checks it is current.
import { mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { Effect } from "effect";
import { describe, expect, it, vi } from "vitest";
import { CodeBotDatabase } from "../../backend/codebot-database";
import { WORKFLOW_FOLDERS_FILE, WorkflowFoldersStore } from "../../backend/workflow-folders-store";
import { WorkflowGitHubStore } from "../../backend/workflows/workflow-github-store";
import { WorkflowRunStore } from "../../backend/workflows/workflow-run-store";
import { WorkflowStore, WorkflowStoreError } from "../../backend/workflows/workflow-store";
import { workflowScheduleDueAt } from "../../backend/workflows/workflow-triggers";
import { createWorkflows, type WorkflowsHandle } from "../../backend/workflows/workflows";
import { GitHubOperationError } from "../github-effects";
import { registerIpcGroup } from "../ipc/define-ipc-group";
import { workflowIpcHandlers } from "../ipc/workflow-handlers";
import { WorkflowFoldersService } from "../workflow-folders-service";

const { registrations } = vi.hoisted(() => ({
  registrations: new Map<string, (event: unknown, payload?: unknown) => unknown>(),
}));

vi.mock("electron", () => ({
  ipcMain: {
    handle(channel: string, listener: (event: unknown, payload?: unknown) => unknown) {
      registrations.set(channel, listener);
    },
  },
  app: { getPath: () => tmpdir() },
  dialog: { showSaveDialog: () => Promise.resolve({ canceled: true }) },
}));

// Ids made with `randomUUID` are counters (the Rust side makes real ones; the replay compares them by first appearance).
vi.mock("node:crypto", async (importOriginal) => {
  const original = await importOriginal<typeof import("node:crypto")>();
  let counter = 0;
  return { ...original, randomUUID: () => `uuid-${String(++counter).padStart(6, "0")}` };
});

const FIXTURES = join(
  import.meta.dirname,
  "..",
  "..",
  "..",
  "crates",
  "workflow-app",
  "tests",
  "workflows",
  "fixtures.json",
);
const TRUSTED = { senderFrame: { url: "codebot-app://app/index.html" }, sender: { id: 1 } };
const ROOT = "<root>";
/** The app's time zone (`serverTimezone.effective()`) of the run. */
const ZONE = "Europe/Berlin";

// biome-ignore lint/suspicious/noExplicitAny: the recorder passes any JSON through.
type Json = any;
type Step =
  | { kind: "clock"; now: string }
  | { kind: "sql"; sql: string; params: (string | number | null)[] }
  | { kind: "delivery"; deliveryId: string; status: string | null }
  | { kind: "write"; path: string; text: string }
  | { kind: "restart" }
  | { kind: "sweep"; seen: Json[] }
  | { kind: "idle"; seen: Json[] }
  | {
      kind: "call";
      channel: string;
      payload: Json;
      result?: Json;
      error?: { message: string; reference: string | null };
      seen: Json[];
    }
  | { kind: "dump"; tables: Record<string, Json[]>; files: Record<string, string | null> };

const DUMPS: Record<string, string> = {
  workflows: "SELECT * FROM workflows ORDER BY rowid",
  workflow_nodes: "SELECT * FROM workflow_nodes ORDER BY rowid",
  workflow_edges: "SELECT * FROM workflow_edges ORDER BY rowid",
  workflow_versions: "SELECT * FROM workflow_versions ORDER BY rowid",
  workflow_triggers: "SELECT * FROM workflow_triggers ORDER BY rowid",
  workflow_runs: "SELECT * FROM workflow_runs ORDER BY rowid",
  workflow_steps: "SELECT * FROM workflow_steps ORDER BY rowid",
};

const json = <T>(value: T): T => JSON.parse(JSON.stringify(value ?? null));

/**
 * The ids of the stores, in the order they are made (the Rust replay uses `set_test_ids`): rows made in the same
 * millisecond are read back in id order, so random ids would make the order random.
 */
let made = 0;
const nextId = () => `00000000-0000-4000-8000-${(++made).toString(16).padStart(12, "0")}`;

/**
 * The services around the workflows. `tests/workflows_parity.rs` has the same doubles: everything they see is
 * written down in order, and a few names choose a failure.
 */
class Doubles {
  readonly seen: Json[] = [];
  readonly deliveries = new Map<string, string>();
  handoffs = 0;
  texts = 0;
  /** The model, media, post and GitHub doubles wait until an `idle` step opens them (so they never race a call). */
  open = false;

  note(entry: Json): void {
    this.seen.push(json(entry));
  }

  async until(): Promise<void> {
    while (!this.open) await pause();
  }
}

const pause = () => new Promise<void>((resolve) => setTimeout(resolve, 5));

/** A background double: it runs once an `idle` step opens the gate. */
function gated<A, E>(doubles: Doubles, work: () => Effect.Effect<A, E>): Effect.Effect<A, E> {
  return Effect.promise(() => doubles.until()).pipe(Effect.flatMap(work));
}

class Recorder {
  readonly steps: Step[] = [];
  readonly root: string;
  readonly userData: string;
  readonly database: CodeBotDatabase;
  readonly doubles = new Doubles();
  workflows: WorkflowsHandle | null = null;

  constructor(root: string, database: CodeBotDatabase) {
    this.root = root;
    this.userData = join(root, "user-data");
    this.database = database;
  }

  real(value: Json): Json {
    return JSON.parse(JSON.stringify(value ?? null).replaceAll(ROOT, this.root.replaceAll("\\", "\\\\")));
  }

  rooted(value: Json): Json {
    return JSON.parse(JSON.stringify(value ?? null).replaceAll(this.root, ROOT));
  }

  async build(): Promise<void> {
    const doubles = this.doubles;
    const database = this.database;
    const workflows = await Effect.runPromise(
      createWorkflows({
        store: new WorkflowStore({ database, nextDueAt: workflowScheduleDueAt(() => ZONE), createId: nextId }),
        runs: new WorkflowRunStore({ database, createId: nextId }),
        github: new WorkflowGitHubStore({ database }),
        githubApp: () => null,
        watchGitHub: (repositories) => doubles.note({ call: "watchGitHub", repositories }),
        delivery: (deliveryId) => {
          doubles.note({ call: "delivery", deliveryId });
          const status = doubles.deliveries.get(deliveryId);
          if (status === undefined) return null;
          return { status: status as never, turnId: status === "completed" ? `turn-${deliveryId}` : null, error: null };
        },
        turnAnswer: (agentId, turnId) => {
          doubles.note({ call: "turnAnswer", agentId, turnId });
          return `The answer of ${turnId}.`;
        },
        sendHandoff: (input) =>
          Effect.sync(() => {
            doubles.note({ call: "sendHandoff", input });
            doubles.handoffs += 1;
            return `handoff-${doubles.handoffs}`;
          }),
        stopDelivery: (agentId, deliveryId) =>
          Effect.suspend(() => {
            doubles.note({ call: "stopDelivery", agentId, deliveryId });
            return agentId === "agent-stuck"
              ? Effect.fail({ cause: new Error("The delivery could not be stopped.") })
              : Effect.void;
          }),
        generateText: (request) =>
          gated(doubles, () => {
            doubles.note({ call: "generateText", request });
            if (request.prompt.includes("FAIL")) return Effect.fail({ message: "The model could not answer." });
            doubles.texts += 1;
            return Effect.succeed(`Model text ${doubles.texts}.`);
          }),
        chooseTextModel: (request) =>
          gated(doubles, () => {
            const asked = { provider: request.provider, model: request.model, effort: request.effort };
            doubles.note({ call: "chooseTextModel", request: asked });
            return Effect.succeed({
              provider: request.provider ?? "codex",
              model: request.model ?? "model-default",
              effort: request.effort ?? "medium",
            });
          }),
        generateMedia: (request) =>
          gated(doubles, () => {
            doubles.note({ call: "generateMedia", request });
            return Effect.succeed("picture-1");
          }),
        sizePicture: (attachmentId, size) =>
          gated(doubles, () => {
            doubles.note({ call: "sizePicture", attachmentId, size });
            return Effect.succeed(`${attachmentId}-sized`);
          }),
        keepPicture: (draftId, types) =>
          Effect.suspend(() => {
            doubles.note({ call: "keepPicture", draftId, types: [...types] });
            if (draftId === "draft-missing") return Effect.succeed("missing" as const);
            if (draftId === "draft-type") return Effect.succeed("type" as const);
            if (draftId === "draft-broken") return Effect.fail({ cause: new Error("The draft could not be kept.") });
            return Effect.succeed(`kept-${draftId}`);
          }),
        mediaProviders: () => {
          doubles.note({ call: "mediaProviders" });
          return { sunra: true, higgsfield: false, accounts: [] };
        },
        mediaCredits: (only) =>
          Effect.sync(() => {
            doubles.note({ call: "mediaCredits", only: only ?? null });
            return { sunra: { available: 12, quota: null }, higgsfield: null, accounts: null };
          }),
        mediaCatalog: (only) =>
          Effect.sync(() => {
            doubles.note({ call: "mediaCatalog", only: only ?? null });
            return { models: [] };
          }),
        mediaPrice: (request) =>
          Effect.sync(() => {
            doubles.note({ call: "mediaPrice", request });
            return { credits: 7 };
          }),
        notify: (notice) => doubles.note({ call: "notify", notice }),
        connectionOn: (connectionId) => connectionId === "conn-on",
        post: (connectionId, placeId, markdown) =>
          gated(doubles, () => {
            doubles.note({ call: "post", connectionId, placeId, markdown });
            return Effect.succeed({ posted: true as const });
          }),
        githubApi: {
          attachFiles: (change) =>
            gated(doubles, () => {
              doubles.note({ call: "githubAttachFiles", change });
              return Effect.succeed(change);
            }),
          change: (change) =>
            gated(doubles, () => {
              doubles.note({ call: "githubChange", change });
              return change.title.includes("refused")
                ? Effect.fail({ code: "noWrite" as const, message: "GitHub refused the change." })
                : Effect.succeed({
                    created: { kind: "issue" as const, number: 7 },
                    url: "https://github.com/octo/app/issues/7",
                  });
            }),
          options: () => Effect.fail({ code: "notConnected" as const, message: "Not connected." }),
          recentEvents: (repository, event) =>
            Effect.sync(() => {
              doubles.note({ call: "githubRecentEvents", repository, event });
              return [];
            }),
        },
        changed: (workflowId, agentId) =>
          doubles.note({
            event: { type: "workflows-changed", workflowId, ...(agentId === undefined ? {} : { agentId }) },
          }),
        rearm: () => doubles.note({ call: "armRoutines" }),
        timezone: () => ZONE,
        rustPlanner: null,
      }),
    );
    const folderStore = new WorkflowFoldersStore(join(this.userData, WORKFLOW_FOLDERS_FILE));
    await Effect.runPromise(folderStore.initialize());
    folderStore.onChanged(() => doubles.note({ event: { type: "workflow-folders-changed" } }));
    registrations.clear();
    registerIpcGroup(
      "workflows",
      workflowIpcHandlers({
        workflows,
        events: {
          rotateWorkflowSecret: (input: Json) =>
            Effect.suspend(() => {
              doubles.note({ call: "rotateWorkflowSecret", input });
              return input.nodeId === "gone"
                ? Effect.fail({ cause: new Error("The webhook trigger is gone.") })
                : Effect.succeed({ secret: `secret-${input.nodeId}` });
            }),
        } as never,
        github: {
          catalog: () =>
            Effect.sync(() => {
              doubles.note({ call: "githubCatalog" });
              return {
                connected: true,
                repositories: [{ fullName: "octo/app", private: false, canWrite: true, events: ["issues"] }],
              };
            }),
          options: (repository: string) =>
            Effect.suspend(() => {
              doubles.note({ call: "githubOptions", repository });
              return repository === "octo/gone"
                ? Effect.fail(
                    new GitHubOperationError({
                      cause: new WorkflowStoreError({ code: "refused", message: "GitHub has no such repository." }),
                    }),
                  )
                : Effect.succeed({ labels: ["bug"], assignees: [], branches: ["main"] });
            }),
        } as never,
        workflowFolders: new WorkflowFoldersService({ store: folderStore, workflows }),
        remoteServers: {
          supportsCapability: () => false,
          request: () => Effect.die("no remote servers"),
          downloadAttachment: () => Effect.die("no remote servers"),
        },
        workflowFiles: { source: () => Effect.die("no export"), bytes: () => Effect.die("no export") } as never,
        getMainWindow: () => null,
        translate: (() => "") as never,
      }).workflows,
    );
    this.workflows = workflows;
  }

  async restart(): Promise<void> {
    if (this.workflows) await Effect.runPromise(this.workflows.close());
    this.workflows = null;
    this.steps.push({ kind: "restart" });
    await this.build();
  }

  /** `sweep()`, as the agent events start it. */
  async sweep(): Promise<void> {
    if (!this.workflows) throw new Error("No workflows.");
    this.doubles.seen.length = 0;
    await Effect.runPromise(this.workflows.sweep());
    this.steps.push({ kind: "sweep", seen: this.rooted(this.doubles.seen.splice(0)) });
  }

  /** Opens the background doubles and waits until the engine is quiet (no work, no new calls for 50 ms). */
  async idle(): Promise<void> {
    if (!this.workflows) throw new Error("No workflows.");
    this.doubles.seen.length = 0;
    this.doubles.open = true;
    let quiet = 0;
    let count = -1;
    for (let round = 0; round < 2000 && quiet < 10; round += 1) {
      await pause();
      const busy = this.workflows.working() || this.doubles.seen.length !== count;
      count = this.doubles.seen.length;
      quiet = busy ? 0 : quiet + 1;
    }
    this.doubles.open = false;
    this.steps.push({ kind: "idle", seen: this.rooted(this.doubles.seen.splice(0)) });
  }

  clock(now: string): void {
    vi.setSystemTime(new Date(now));
    this.steps.push({ kind: "clock", now });
  }

  sql(sql: string, ...params: (string | number | null)[]): void {
    this.database.connection.prepare(sql).run(...params);
    this.steps.push({ kind: "sql", sql, params });
  }

  delivery(deliveryId: string, status: string | null): void {
    if (status === null) this.doubles.deliveries.delete(deliveryId);
    else this.doubles.deliveries.set(deliveryId, status);
    this.steps.push({ kind: "delivery", deliveryId, status });
  }

  write(path: string, text: string): void {
    writeFileSync(this.real(path), text);
    this.steps.push({ kind: "write", path, text });
  }

  async call(channel: string, payload: Json): Promise<Json> {
    const listener = registrations.get(channel);
    if (!listener) throw new Error(`No handler for ${channel}.`);
    this.doubles.seen.length = 0;
    try {
      const result = json(await listener(TRUSTED, this.real(payload)));
      const seen = this.rooted(this.doubles.seen.splice(0));
      this.steps.push({ kind: "call", channel, payload, result: this.rooted(result), seen });
      return result;
    } catch (error) {
      if (!(error instanceof Error)) throw error;
      const reference = /^Error\[ref:(.+)\]$/u.exec(error.name)?.[1] ?? null;
      const seen = this.rooted(this.doubles.seen.splice(0));
      this.steps.push({
        kind: "call",
        channel,
        payload,
        error: { message: this.rooted(error.message), reference },
        seen,
      });
      return undefined;
    }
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
    this.steps.push({ kind: "dump", tables, files: texts });
  }
}

const local = (payload?: Json) => (payload === undefined ? { serverId: "local" } : { serverId: "local", payload });
const at = (clock: string) => `2026-11-01T${clock}.000Z`;
const FOLDERS_FILE = `${ROOT}/user-data/${WORKFLOW_FOLDERS_FILE}`;
const point = { x: 0, y: 0 };
const node = (id: string, kind: string, fields: Json, extra: Json = {}) => ({ id, kind, at: point, fields, ...extra });
const edge = (id: string, from: string, to: string, extra: Json = {}) => ({ id, from, to, type: "text", ...extra });
const graph = (nodes: Json[], edges: Json[] = []) => ({ nodes, edges, strokes: [] });

const SIMPLE = graph(
  [
    node("t", "trigger", { trigger: "manual" }),
    node("p", "prompt", { text: "Ticket: a refund for order 7." }),
    node("m", "llm", { prompt: "Read the ticket." }),
    node("o", "output", { target: "notify" }),
  ],
  [edge("e1", "t", "m"), edge("e2", "p", "m"), edge("e3", "m", "o")],
);

const SCHEDULED = graph(
  [
    node(
      "s1",
      "trigger",
      { trigger: "schedule", timezone: "America/New_York" },
      { schedule: { kind: "daily", time: "09:30" } },
    ),
    node(
      "s2",
      "trigger",
      { trigger: "schedule" },
      { schedule: { kind: "interval", amount: 2, unit: "hours", anchorAt: "2026-11-01T08:15:00.000Z" } },
    ),
    node("w", "trigger", { trigger: "webhook" }),
    node("o", "output", { target: "notify" }),
  ],
  [edge("e1", "s1", "o"), edge("e2", "s2", "o"), edge("e3", "w", "o")],
);

const ENGINE = graph(
  [
    node("t", "trigger", { trigger: "manual" }),
    node("p", "prompt", { text: "Hello from the prompt." }),
    node("a", "agent", { agentId: "agent-1", task: "Check the text." }),
    node("q", "approval", { question: "Send it?" }),
    node("o", "output", { target: "notify", title: "Done" }),
  ],
  [edge("e1", "t", "a"), edge("e2", "p", "a"), edge("e3", "a", "q"), edge("e4", "q", "o")],
);

const GITHUB = graph(
  [
    node("g1", "trigger", {
      trigger: "github",
      repository: "octo/app",
      repositories: "octo/app\nocto/lib",
      event: "pr.opened",
    }),
    node("g2", "trigger", {
      trigger: "github",
      repository: "octo/new",
      repositories: "octo/app\nocto/lib",
      event: "comment",
    }),
    node("g3", "trigger", { trigger: "github", repository: "octo/app", event: "issue.opened" }),
    node("o", "output", { target: "notify" }),
  ],
  [edge("e1", "g1", "o"), edge("e2", "g2", "o"), edge("e3", "g3", "o")],
);

async function scenario(r: Recorder): Promise<void> {
  r.clock(at("09:00:00"));
  await r.build();

  // Boot reads and request checks.
  await r.call("workflows:list", local());
  await r.call("workflows:folders", local());
  await r.call("workflows:list", 5);
  await r.call("workflows:list", {});
  await r.call("workflows:list", { serverId: "  " });
  await r.call("workflows:list", { serverId: "x".repeat(129) });
  await r.call("workflows:get", local());
  await r.call("workflows:get", local(""));
  await r.call("workflows:get", local("x".repeat(129)));
  await r.call("workflows:get", local("workflow-missing"));
  await r.call("workflows:versions", local("workflow-missing"));
  await r.call("workflows:runs", local({ workflowId: "workflow-missing", limit: 5 }));
  await r.call("workflows:github-history", local("workflow-missing"));

  // Creation and its refusals.
  await r.call("workflows:create", local(null));
  await r.call("workflows:create", local({ title: "   " }));
  await r.call("workflows:create", local({ title: "x".repeat(161) }));
  await r.call("workflows:create", local({ title: "A", paused: false }));
  await r.call("workflows:create", local({ title: "A", graph: { nodes: [] } }));
  await r.call("workflows:create", local({ title: "A", graph: graph([], [edge("e", "x", "y")]) }));
  await r.call(
    "workflows:create",
    local({
      title: "A",
      graph: graph([node("a", "prompt", {}), node("b", "output", {})], [edge("e", "a", "b"), edge("f", "a", "b")]),
    }),
  );
  await r.call(
    "workflows:create",
    local({
      title: "A",
      graph: graph([
        node(
          "s",
          "trigger",
          { trigger: "schedule" },
          { schedule: { kind: "interval", amount: 1, unit: "minutes", anchorAt: at("09:00:00") } },
        ),
      ]),
    }),
  );
  const alpha = await r.call("workflows:create", local({ title: "  Alpha  " }));
  r.clock(at("09:01:00"));
  const beta = await r.call("workflows:create", local({ title: "Beta", graph: SIMPLE, paused: true }));
  r.clock(at("09:02:00"));
  const gamma = await r.call("workflows:create", local({ title: "Gamma", graph: SCHEDULED }));
  r.clock(at("09:03:00"));
  const delta = await r.call("workflows:create", local({ title: "Delta", graph: GITHUB }));
  const failed = r.steps.filter((step) => step.kind === "call" && step.error && step.channel === "workflows:create");
  if (!gamma || !delta) throw new Error(JSON.stringify(failed.at(-1)));
  const alphaId = alpha.summary.id;
  const betaId = beta.summary.id;
  const gammaId = gamma.summary.id;
  const deltaId = delta.summary.id;
  await r.call("workflows:list", local());
  await r.call("workflows:get", local(gammaId));
  r.dump([]);

  // Rename and pause.
  r.clock(at("09:10:00"));
  await r.call("workflows:rename", local({ workflowId: alphaId, title: "  Alpha one " }));
  await r.call("workflows:rename", local({ workflowId: alphaId, title: "" }));
  await r.call("workflows:rename", local({ workflowId: "workflow-missing", title: "X" }));
  await r.call("workflows:setPaused", local({ workflowId: alphaId, paused: true }));
  await r.call("workflows:setPaused", local({ workflowId: alphaId, paused: "yes" }));
  await r.call("workflows:setPaused", local({ workflowId: "workflow-missing", paused: false }));
  await r.call("workflows:setPaused", local({ workflowId: deltaId, paused: true }));
  await r.call("workflows:setPaused", local({ workflowId: deltaId, paused: false }));

  // Graph saves, versions.
  r.clock(at("09:20:00"));
  await r.call("workflows:save-graph", local({ workflowId: alphaId, baseRevision: 0, graph: SIMPLE }));
  await r.call("workflows:save-graph", local({ workflowId: alphaId, baseRevision: 0, graph: SIMPLE }));
  await r.call("workflows:save-graph", local({ workflowId: alphaId, baseRevision: -1, graph: SIMPLE }));
  await r.call("workflows:save-graph", local({ workflowId: alphaId, baseRevision: 1 }));
  await r.call("workflows:save-graph", local({ workflowId: "workflow-missing", baseRevision: 0, graph: SIMPLE }));
  r.clock(at("09:40:00"));
  await r.call("workflows:save-graph", local({ workflowId: alphaId, baseRevision: 1, graph: SCHEDULED }));
  await r.call("workflows:save-graph", local({ workflowId: alphaId, baseRevision: 2, graph: GITHUB }));
  const versions = await r.call("workflows:versions", local(alphaId));
  await r.call("workflows:versions", local(""));
  const first = versions?.at(-1)?.id ?? "none";
  await r.call("workflows:version-graph", local({ workflowId: alphaId, versionId: first }));
  await r.call("workflows:version-graph", local({ workflowId: alphaId, versionId: "version-missing" }));
  await r.call("workflows:version-graph", local({ workflowId: alphaId }));
  r.clock(at("09:50:00"));
  await r.call("workflows:restore-version", local({ workflowId: alphaId, versionId: first }));
  await r.call("workflows:restore-version", local({ workflowId: alphaId, versionId: "version-missing" }));
  await r.call("workflows:versions", local(alphaId));
  r.dump([]);

  // Runs and steps (written as the engine would).
  r.clock(at("10:00:00"));
  const runGraph = JSON.stringify(SIMPLE);
  for (const [runId, number, startedAt, status] of [
    ["run-1", 1, at("10:00:01"), "done"],
    ["run-2", 2, at("10:00:02"), "running"],
    ["run-3", 3, at("10:00:02"), "failed"],
  ] as const)
    r.sql(
      `INSERT INTO workflow_runs (run_id, workflow_id, number, trigger_node_id, from_node_id, source, scheduled_for,
         idempotency_key, graph_revision, graph_json, payload, status, error, started_at, ended_at, updated_at)
       VALUES (?, ?, ?, 't', NULL, 'manual', NULL, ?, 1, ?, NULL, ?, ?, ?, ?, ?)`,
      runId,
      betaId,
      number,
      `key-${runId}`,
      runGraph,
      status,
      status === "failed" ? "The model failed." : null,
      startedAt,
      status === "running" ? null : startedAt,
      startedAt,
    );
  r.sql(
    `INSERT INTO workflow_runs (run_id, workflow_id, number, trigger_node_id, from_node_id, source, scheduled_for,
       idempotency_key, graph_revision, graph_json, payload, status, error, started_at, ended_at, updated_at)
     VALUES ('run-bad', ?, 4, NULL, NULL, 'manual', NULL, 'key-bad', 1, '{"nodes":5}', NULL, 'done', NULL, ?, ?, ?)`,
    betaId,
    at("09:59:00"),
    at("09:59:00"),
    at("09:59:00"),
  );
  const insertStep = `INSERT INTO workflow_steps (step_id, workflow_id, run_id, node_id, attempt, request_id, kind, agent_id,
      status, delivery_id, turn_id, input, settings_json, sources_json, output, branch, error, started_at, ended_at,
      created_at, updated_at)
    VALUES (?, ?, ?, ?, 1, ?, ?, ?, ?, ?, NULL, '', ?, ?, ?, ?, NULL, ?, ?, ?, ?)`;
  r.sql(
    insertStep,
    "step-1",
    betaId,
    "run-1",
    "m",
    "req-1",
    "llm",
    null,
    "done",
    null,
    '{"model":"m-1","temperature":0.5}',
    '[{"from":"p","type":"text","stepId":null,"attachmentId":null}]',
    "An answer.",
    null,
    at("10:00:01"),
    at("10:00:01"),
    at("10:00:01"),
    at("10:00:01"),
  );
  r.sql(
    insertStep,
    "step-2",
    betaId,
    "run-2",
    "a",
    "req-2",
    "agent",
    "agent-1",
    "running",
    "delivery-1",
    null,
    null,
    null,
    null,
    at("10:00:02"),
    null,
    at("10:00:02"),
    at("10:00:02"),
  );
  r.sql(
    insertStep,
    "step-3",
    betaId,
    "run-2",
    "c",
    "req-3",
    "condition",
    null,
    "done",
    null,
    null,
    null,
    "yes",
    "yes",
    at("10:00:02"),
    at("10:00:03"),
    at("10:00:03"),
    at("10:00:03"),
  );
  r.sql(
    insertStep,
    "step-4",
    betaId,
    null,
    "p",
    "req-4",
    "prompt",
    null,
    "done",
    null,
    null,
    null,
    "Solo.",
    null,
    at("09:58:00"),
    at("09:58:00"),
    at("09:58:00"),
    at("09:58:00"),
  );
  r.sql(
    insertStep,
    "step-5",
    betaId,
    null,
    "a",
    "req-5",
    "agent",
    "agent-stuck",
    "running",
    "delivery-2",
    null,
    null,
    null,
    null,
    at("09:58:30"),
    null,
    at("09:58:30"),
    at("09:58:30"),
  );
  r.delivery("delivery-1", "queued");
  r.delivery("delivery-2", "running");
  await r.call("workflows:runs", local({ workflowId: betaId, limit: 2 }));
  await r.call("workflows:runs", local({ workflowId: betaId, limit: 2, before: `${at("10:00:02")}|run-2` }));
  await r.call("workflows:runs", local({ workflowId: betaId, limit: 50, before: "no-bar" }));
  await r.call("workflows:runs", local({ workflowId: betaId, limit: 51 }));
  await r.call("workflows:runs", local({ workflowId: betaId, limit: 0 }));
  await r.call("workflows:runs", local({ workflowId: betaId, limit: 1, before: "" }));
  await r.call("workflows:run", local("run-2"));
  await r.call("workflows:run", local("run-missing"));
  await r.call("workflows:run", local("run-bad"));
  await r.call("workflows:step-settings", local("step-1"));
  await r.call("workflows:step-settings", local("step-2"));
  await r.call("workflows:step-settings", local("step-missing"));
  r.delivery("delivery-1", "running");
  await r.call("workflows:run", local("run-2"));

  // The GitHub history.
  r.sql(
    `INSERT INTO workflow_github_runs (run_id, workflow_id, node_id, delivery_id, repository, number, pull_request, title,
       caused_by_bot, started_at) VALUES ('run-2', ?, 't', 'gh-1', 'octo/app', 12, 1, 'Fix it', 0, ?)`,
    betaId,
    at("10:00:02"),
  );
  r.sql(
    `INSERT INTO workflow_github_deliveries (workflow_id, node_id, delivery_id, event, repository, number, pull_request,
       title, received_at, outcome, reason, run_id, payload, caused_by_bot)
     VALUES (?, 't', 'gh-1', 'pr.opened', 'octo/app', 12, 1, 'Fix it', ?, 'started', NULL, 'run-2', NULL, 0)`,
    betaId,
    at("10:00:02"),
  );
  r.sql(
    `INSERT INTO workflow_github_deliveries (workflow_id, node_id, delivery_id, event, repository, number, pull_request,
       title, received_at, outcome, reason, run_id, payload, caused_by_bot)
     VALUES (?, 't', 'gh-2', 'comment', NULL, NULL, NULL, NULL, ?, 'skipped', 'filter', NULL, NULL, 0)`,
    betaId,
    at("10:00:05"),
  );
  await r.call("workflows:github-history", local(betaId));
  await r.call("workflows:github-history", local(alphaId));

  // The other services.
  await r.call("workflows:keep-picture", local("draft-1"));
  await r.call("workflows:keep-picture", local("draft-missing"));
  await r.call("workflows:keep-picture", local("draft-type"));
  await r.call("workflows:keep-picture", local("draft-broken"));
  await r.call("workflows:keep-picture", local(""));
  await r.call("workflows:media-providers", local());
  await r.call("workflows:media-credits", local());
  await r.call("workflows:media-catalog", local());
  const price = {
    model: "sunra-image",
    kind: "image",
    aspect: "1:1",
    duration: 0,
    resolution: null,
    transparent: false,
  };
  await r.call("workflows:media-price", local(price));
  await r.call(
    "workflows:media-price",
    local({ ...price, options: [{ name: "style", value: "flat", extra: 1 }], extra: 2 }),
  );
  await r.call("workflows:media-price", local({ ...price, options: [] }));
  await r.call("workflows:media-price", local({ ...price, aspect: "2:1" }));
  await r.call("workflows:media-price", local({ ...price, duration: 1.5 }));
  await r.call("workflows:media-price", local({ ...price, resolution: "x".repeat(17) }));
  await r.call("workflows:media-price", local({ ...price, options: [{ name: "style", value: "" }] }));
  await r.call("workflows:rotate-webhook-secret", local({ workflowId: gammaId, nodeId: "w" }));
  await r.call("workflows:rotate-webhook-secret", local({ workflowId: gammaId, nodeId: "gone" }));
  await r.call("workflows:rotate-webhook-secret", local({ workflowId: gammaId }));
  await r.call("workflows:github-catalog", local());
  await r.call("workflows:github-options", local({ repository: "octo/app" }));
  await r.call("workflows:github-options", local({ repository: "octo/gone" }));
  await r.call("workflows:github-options", local({ repository: "not a repository" }));

  // Workflow folders.
  r.clock(at("11:00:00"));
  await r.call(
    "workflows:folder-action",
    local({ type: "create", id: "folder-a", name: " Ideas ", workflowIds: [alphaId, betaId, alphaId] }),
  );
  await r.call("workflows:folder-action", local({ type: "create", id: "folder-a", name: "Again" }));
  await r.call(
    "workflows:folder-action",
    local({ type: "create", id: "folder-b", name: "Later", workflowIds: ["workflow-missing"] }),
  );
  await r.call("workflows:folder-action", local({ type: "create", id: "folder-b", name: "   " }));
  await r.call("workflows:folder-action", local({ type: "create", id: "folder-b", name: "Later" }));
  await r.call("workflows:folder-action", local({ type: "rename", folderId: "folder-b", name: "Later" }));
  await r.call("workflows:folder-action", local({ type: "rename", folderId: "folder-b", name: "Soon" }));
  await r.call("workflows:folder-action", local({ type: "rename", folderId: "folder-x", name: "Soon" }));
  await r.call("workflows:folder-action", local({ type: "place", workflowIds: [gammaId], folderId: "folder-b" }));
  await r.call("workflows:folder-action", local({ type: "place", workflowIds: [gammaId], folderId: "folder-b" }));
  await r.call("workflows:folder-action", local({ type: "place", workflowIds: [betaId], folderId: null }));
  await r.call("workflows:folder-action", local({ type: "place", workflowIds: ["workflow-missing"], folderId: null }));
  await r.call("workflows:folder-action", local({ type: "place", workflowIds: [betaId], folderId: "folder-x" }));
  await r.call("workflows:folder-action", local({ type: "place", workflowIds: [betaId] }));
  await r.call("workflows:folder-action", local({ type: "move", workflowIds: [] }));
  await r.call("workflows:folder-action", local({ type: "rename", folderId: "folder-b", name: "x".repeat(81) }));
  await r.call("workflows:folder-action", local({ type: "delete", folderId: "folder-a" }));
  await r.call("workflows:folder-action", local({ type: "delete", folderId: "folder-a" }));
  await r.call("workflows:folders", local());
  r.dump([FOLDERS_FILE]);

  // Deletes: the open steps stop first (a delivery that does not stop is logged).
  r.clock(at("12:00:00"));
  await r.call("workflows:delete", local(betaId));
  await r.call("workflows:delete", local(betaId));
  await r.call("workflows:delete", local(""));
  await r.call("workflows:folders", local());
  await r.call("workflows:list", local());

  // A restart reads the folders file again; a damaged file starts empty (and is set aside).
  await r.restart();
  await r.call("workflows:folders", local());
  await r.call("workflows:delete", local(gammaId));
  await r.call("workflows:folders", local());
  await r.call("workflows:get", local(deltaId));
  r.dump([FOLDERS_FILE]);
  r.clock(at("13:00:00"));
  r.write(FOLDERS_FILE, "{oops");
  await r.restart();
  await r.call("workflows:folders", local());
  await r.call(
    "workflows:folder-action",
    local({ type: "create", id: "folder-c", name: "Fresh", workflowIds: [deltaId] }),
  );
  r.dump([FOLDERS_FILE, `${FOLDERS_FILE}.corrupt-${Date.parse(at("13:00:00"))}`]);
  await engine(r);
  await outputs(r);
}

/** The run engine: runs, agent hand-offs, the sweep, approvals, stops, retries and solo steps. */
async function engine(r: Recorder): Promise<void> {
  r.clock(at("14:00:00"));
  const created = await r.call("workflows:create", local({ title: "Engine", graph: ENGINE }));
  const engineId = created.summary.id;
  r.clock(at("14:01:00"));
  const first = await r.call("workflows:start-run", local({ workflowId: engineId, requestId: "req-run-1" }));
  await r.call("workflows:start-run", local({ workflowId: engineId, requestId: "req-run-1" }));
  await r.call("workflows:start-run", local({ workflowId: engineId, requestId: "req-run-x", fromNodeId: "nope" }));
  await r.call("workflows:start-run", local({ workflowId: "workflow-missing", requestId: "req-run-x" }));
  await r.call("workflows:start-run", local({ workflowId: engineId }));
  const runId = first.run.id;
  r.clock(at("14:02:00"));
  r.delivery("handoff-1", "queued");
  await r.sweep();
  await r.call("workflows:run", local(runId));
  r.delivery("handoff-1", "completed");
  r.clock(at("14:03:00"));
  await r.sweep();
  const waiting = await r.call("workflows:run", local(runId));
  const approval = waiting.steps.find((step: Json) => step.nodeId === "q");
  await r.call("workflows:decide", local({ stepId: "step-missing", approved: true }));
  await r.call("workflows:decide", local({ stepId: approval.id }));
  r.clock(at("14:04:00"));
  await r.call("workflows:decide", local({ stepId: approval.id, approved: true }));
  await r.call("workflows:decide", local({ stepId: approval.id, approved: true }));
  await r.call("workflows:run", local(runId));
  r.dump([]);

  // A second run: its agent step stops, is tried again, then the run stops.
  r.clock(at("14:10:00"));
  const second = await r.call("workflows:start-run", local({ workflowId: engineId, requestId: "req-run-2" }));
  const agentStep = second.steps.find((step: Json) => step.nodeId === "a");
  await r.call("workflows:stop-step", local(agentStep.id));
  await r.call("workflows:stop-step", local(agentStep.id));
  await r.call("workflows:stop-step", local("step-missing"));
  r.clock(at("14:11:00"));
  const retried = await r.call("workflows:retry-step", local({ stepId: agentStep.id, requestId: "req-retry-1" }));
  await r.call("workflows:retry-step", local({ stepId: retried.id, requestId: "req-retry-2" }));
  await r.call("workflows:retry-step", local({ stepId: "step-missing", requestId: "req-retry-3" }));
  r.clock(at("14:12:00"));
  await r.call("workflows:stop-run", local(second.run.id));
  await r.call("workflows:stop-run", local("run-missing"));
  await r.call("workflows:run", local(second.run.id));

  // Steps alone, and the GitHub trigger without a GitHub connection.
  r.clock(at("14:20:00"));
  await r.call("workflows:run-step", local({ workflowId: engineId, nodeId: "p", requestId: "req-solo-1" }));
  await r.call("workflows:run-step", local({ workflowId: engineId, nodeId: "a", requestId: "req-solo-2" }));
  await r.call("workflows:run-step", local({ workflowId: engineId, nodeId: "nope", requestId: "req-solo-3" }));
  await r.call("workflows:run-step", local({ workflowId: "workflow-missing", nodeId: "p", requestId: "req-solo-4" }));
  await r.call("workflows:github-run-last-event", local({ workflowId: engineId, nodeId: "t", requestId: "req-gh" }));
  r.clock(at("14:21:00"));
  await r.sweep();
  await r.call("workflows:runs", local({ workflowId: engineId, limit: 10 }));
  r.dump([]);
}

const MODEL_CHAT = graph(
  [
    node("t", "trigger", { trigger: "manual" }),
    node("p", "prompt", { text: "Cats sleep a lot." }),
    node("l", "llm", { provider: "codex", model: "model-1", prompt: "Summarize the input." }),
    node("o", "output", { target: "channel", connectionId: "conn-on", placeId: "place-1" }),
  ],
  [edge("e1", "t", "l"), edge("e2", "p", "l"), edge("e3", "l", "o")],
);

const MEDIA_GITHUB = graph(
  [
    node("t", "trigger", { trigger: "manual" }),
    node("i", "image", { media: "image", prompt: "A cat on a hat." }),
    node("g", "output", { target: "github", repository: "octo/app", action: "issue.create", title: "A new picture" }),
  ],
  [edge("e1", "t", "i"), edge("e2", "i", "g", { type: "image" })],
);

const FAILING = graph(
  [
    node("t", "trigger", { trigger: "manual" }),
    node("p", "prompt", { text: "FAIL on purpose." }),
    node("l", "llm", { prompt: "Answer." }),
    node("o", "output", { target: "channel", connectionId: "conn-off", placeId: "place-1" }),
    node("g", "output", { target: "github", repository: "octo/app", action: "issue.create", title: "A refused issue" }),
  ],
  [edge("e1", "t", "l"), edge("e2", "p", "l"), edge("e3", "t", "o"), edge("e4", "p", "g")],
);

/** The model, media, chat and GitHub outputs: the background work runs only inside `idle` steps. */
async function outputs(r: Recorder): Promise<void> {
  r.clock(at("15:00:00"));
  const chat = await r.call("workflows:create", local({ title: "Model and chat", graph: MODEL_CHAT }));
  const media = await r.call("workflows:create", local({ title: "Media and GitHub", graph: MEDIA_GITHUB }));
  const failing = await r.call("workflows:create", local({ title: "Failing", graph: FAILING }));
  r.sql(
    `INSERT INTO projection_messaging_connections
       (connection_id, platform, workspace_id, workspace_name, enabled, created_at, updated_at)
     VALUES ('conn-on', 'slack', 'T1', 'Team', 1, ?, ?)`,
    at("15:00:00"),
    at("15:00:00"),
  );
  r.clock(at("15:01:00"));
  const first = await r.call("workflows:start-run", local({ workflowId: chat.summary.id, requestId: "req-out-1" }));
  await r.idle();
  r.clock(at("15:02:00"));
  await r.sweep();
  await r.idle();
  await r.call("workflows:run", local(first.run.id));
  r.clock(at("15:03:00"));
  const second = await r.call("workflows:start-run", local({ workflowId: media.summary.id, requestId: "req-out-2" }));
  await r.idle();
  r.clock(at("15:04:00"));
  await r.sweep();
  await r.idle();
  await r.call("workflows:run", local(second.run.id));
  r.clock(at("15:05:00"));
  const third = await r.call("workflows:start-run", local({ workflowId: failing.summary.id, requestId: "req-out-3" }));
  await r.idle();
  r.clock(at("15:06:00"));
  await r.sweep();
  await r.idle();
  await r.call("workflows:run", local(third.run.id));
  r.dump([]);
}

async function record(): Promise<Step[]> {
  const root = realpathSync(mkdtempSync(join(tmpdir(), "codebot-workflows-")));
  const userData = join(root, "user-data");
  mkdirSync(userData, { recursive: true });
  const database = new CodeBotDatabase(userData);
  await Effect.runPromise(database.initialize());
  made = 0;
  const recorder = new Recorder(root, database);
  try {
    await scenario(recorder);
  } finally {
    if (recorder.workflows) await Effect.runPromise(recorder.workflows.close());
    database.close();
    rmSync(root, { recursive: true, force: true });
  }
  return recorder.steps;
}

/** The random ids of the stores (`crypto.randomUUID`) as counters, by order of first appearance. */
function sameIds(text: string): string {
  const seen = new Map<string, string>();
  return text.replaceAll(/[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}/gu, (id) => {
    const known = seen.get(id) ?? `uuid-${String(seen.size + 1).padStart(6, "0")}`;
    seen.set(id, known);
    return known;
  });
}

describe("workflow channel parity fixtures", () => {
  it("records the Electron answers", async () => {
    vi.useFakeTimers({ toFake: ["Date"] });
    let steps: Step[];
    try {
      steps = await record();
    } finally {
      vi.useRealTimers();
    }
    const text = sameIds(`${JSON.stringify({ steps }, null, 1)}\n`);
    if (process.env.CODEBOT_WRITE_WORKFLOWS_FIXTURES === "1") {
      mkdirSync(join(FIXTURES, ".."), { recursive: true });
      writeFileSync(FIXTURES, text);
      return;
    }
    expect(JSON.parse(readFileSync(FIXTURES, "utf8"))).toEqual(JSON.parse(text));
  }, 60_000);
});
