// @vitest-environment node
// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: replies are plain JSON.
// biome-ignore-all lint/plugin: results cross the bridge as generic JSON.
// CODEBOT_RUST_DB_WORKFLOWS: the workflow store calls the Rust helper only when the switch is on AND the TS connection
// is not inside a transaction. (a) on, outside: results and rows equal a TS-only copy; (b) on, inside a TS transaction:
// TS runs, no Rust call, no hang, rollback works; (c) off: nothing reaches Rust.
import { existsSync, mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { Effect } from "effect";
import { afterAll, afterEach, beforeAll, describe, expect, it, vi } from "vitest";
import { CodeBotDatabase } from "../../backend/codebot-database";
import { withTransaction } from "../../backend/database/sqlite-transaction";
import { setWorkflowsRust } from "../../backend/database/workflows-route";
import { WorkflowGitHubStore } from "../../backend/workflows/workflow-github-store";
import { WorkflowRunStore } from "../../backend/workflows/workflow-run-store";
import { WorkflowStore } from "../../backend/workflows/workflow-store";
import { createSyncRustDb, resolveMainDbBinary, type SyncRustDb } from "./db-sync";

const binary = resolveMainDbBinary();
const AT = "2026-10-01T08:00:00.000Z";

const node = (id: string, kind: string, x: number, fields: Record<string, unknown> = {}, extra = {}) => ({
  id,
  kind,
  at: { x, y: x / 2 },
  fields,
  ...extra,
});

const graph = {
  nodes: [
    node("t1", "trigger", 0, { trigger: "schedule", timezone: "UTC" }, { schedule: { kind: "daily", time: "09:00" } }),
    node("l1", "llm", 100, { prompt: "héllo" }, { size: { width: 200, height: 80 }, locked: true }),
    node("a1", "agent", 200, { agentId: "agent-9" }),
  ],
  edges: [
    { id: "e1", from: "t1", to: "l1", type: "text" },
    { id: "e2", from: "l1", to: "a1", type: "text" },
  ],
  strokes: [],
};

function makeStore(database: CodeBotDatabase): WorkflowStore {
  let counter = 0;
  return new WorkflowStore({
    database,
    createId: () => `id-${String(++counter).padStart(4, "0")}`,
    nextDueAt: (_schedule, _timezone, now) => new Date(now.getTime() + 3_600_000).toISOString(),
  });
}

/** The Rust path takes an id up front even when the call turns out to be a repeat, so ids are compared by first appearance. */
function renamed(value: unknown): unknown {
  const ids = new Map<string, string>();
  const text = JSON.stringify(value ?? null).replace(/rid-\d{4}/g, (id) => {
    if (!ids.has(id)) ids.set(id, `rid-${ids.size + 1}`);
    return ids.get(id) ?? id;
  });
  return JSON.parse(text);
}

function tables(database: CodeBotDatabase): unknown {
  const all = (sql: string) => database.connection.prepare(sql).all();
  return {
    workflows: all("SELECT * FROM workflows ORDER BY workflow_id"),
    nodes: all("SELECT * FROM workflow_nodes ORDER BY workflow_id, node_id"),
    edges: all("SELECT * FROM workflow_edges ORDER BY workflow_id, edge_id"),
    triggers: all("SELECT * FROM workflow_triggers ORDER BY workflow_id, node_id"),
    versions: all("SELECT * FROM workflow_versions ORDER BY version_id"),
    revocations: all("SELECT * FROM projection_webhook_route_revocations ORDER BY route_id"),
  };
}

describe.skipIf(!existsSync(binary))("workflow store routing rule (CODEBOT_RUST_DB_WORKFLOWS)", () => {
  const dirs: string[] = [];
  let helper: SyncRustDb;
  let calls: string[] = [];
  const rust = {
    call: <T>(method: string, params?: unknown): T => {
      calls.push(method);
      return helper.call<T>(method, params);
    },
  };

  const newDir = () => {
    const dir = mkdtempSync(join(tmpdir(), "codebot-workflows-route-"));
    dirs.push(dir);
    return dir;
  };

  beforeAll(() => {
    vi.useFakeTimers({ toFake: ["Date"] });
    vi.setSystemTime(new Date(AT));
  });

  afterEach(() => {
    setWorkflowsRust(null);
    calls = [];
  });

  afterAll(() => {
    vi.useRealTimers();
    helper?.close();
    for (const dir of dirs) rmSync(dir, { recursive: true, force: true });
  });

  async function open(dir: string, withHelper: boolean): Promise<CodeBotDatabase> {
    if (withHelper) {
      helper?.close();
      helper = createSyncRustDb({ binary, env: { CODEBOT_USER_DATA: dir, CODEBOT_RUST_DB_WORKFLOWS: "1" } });
      helper.call("db:init", { userData: dir, appVersion: "test" });
    }
    const database = new CodeBotDatabase(dir);
    await Effect.runPromise(database.initialize());
    return database;
  }

  function work(database: CodeBotDatabase): unknown[] {
    const store = makeStore(database);
    const at = (minutes: number) => new Date(Date.parse(AT) + minutes * 60_000);
    const first = store.create({ title: "  First ", graph: graph as never }, at(0));
    const id = first.summary.id;
    database.connection
      .prepare(
        "INSERT INTO workflow_trigger_webhooks (workflow_id, node_id, route_id, secret_ciphertext, url, created_at, updated_at) SELECT workflow_id, node_id, 'r1', 's', NULL, ?, ? FROM workflow_triggers LIMIT 1",
      )
      .run(AT, AT);
    store.rename(id, " Renamed ", at(1));
    store.setPaused(id, true, at(2));
    const next = {
      ...graph,
      nodes: [
        node("t1", "trigger", 0, { trigger: "manual" }),
        node("l1", "llm", 150, { prompt: "héllo" }, { locked: true }),
        node("t2", "trigger", 300, { trigger: "schedule" }, { schedule: { kind: "hourly", minute: 5 } }),
      ],
      edges: [{ id: "e1", from: "t1", to: "l1", type: "text" }],
    };
    const saved = store.saveGraph(id, first.revision, next as never, at(10));
    const conflict = store.saveGraph(id, first.revision, next as never, at(11));
    const later = store.saveGraph(id, first.revision + 1, graph as never, at(20));
    const detail = store.detail(id);
    const versions = store.versions(id);
    const oldest = versions.at(-1);
    const restored = oldest ? store.restoreVersion(id, oldest.id, at(30)) : null;
    store.addRunVersion(id, restored?.revision ?? 0, graph as never, at(31));
    const due = store.dueTriggers(at(600));
    const advanced = due[0] ? store.advanceTrigger(due[0], null, at(601)) : null;
    const out = [
      first,
      saved,
      conflict,
      later,
      detail,
      versions,
      restored,
      due,
      advanced,
      store.nextTriggerDueAt(),
      store.list(),
      store.listWithGraphs(),
      store.workflowsOfAgent("agent-9"),
      store.versionGraph(id, oldest?.id ?? ""),
    ];
    const removed = [store.remove(id, at(700)), store.remove(id, at(701))];
    return [...out, removed, store.list()];
  }

  function runWork(database: CodeBotDatabase): unknown[] {
    let counter = 0;
    const store = new WorkflowRunStore({ database, createId: () => `rid-${String(++counter).padStart(4, "0")}` });
    const at = (minutes: number) => new Date(Date.parse(AT) + minutes * 60_000);
    database.connection
      .prepare(
        "INSERT INTO workflows (workflow_id, title, paused, created_at, updated_at) VALUES ('w1', 'One', 0, ?, ?)",
      )
      .run(AT, AT);
    database.connection
      .prepare(
        "INSERT INTO projection_messaging_connections (connection_id, platform, workspace_id, workspace_name, enabled, created_at, updated_at) VALUES ('c1', 'slack', 'ws', 'W', 1, ?, ?)",
      )
      .run(AT, AT);
    const g = { nodes: [node("t1", "trigger", 0, { trigger: "manual" })], edges: [], strokes: [] };
    const input = (key: string) => ({
      workflowId: "w1",
      triggerNodeId: "t1",
      fromNodeId: null,
      source: "manual" as const,
      scheduledFor: null,
      idempotencyKey: key,
      revision: 1,
      graph: g as never,
      payload: "p",
    });
    const first = store.startRun(input("k1"), at(0));
    const again = store.startRun(input("k1"), at(1));
    const second = store.startRun(input("k2"), at(2));
    const withCallback = store.startRun(input("k3"), at(3), () => {});
    const step = (extra: object) =>
      store.addStep(
        {
          workflowId: "w1",
          runId: first.run.id,
          nodeId: "n1",
          kind: "agent",
          requestId: "q1",
          agentId: "a1",
          status: "running",
          input: "in",
          ...extra,
        } as never,
        at(4),
      );
    const s1 = step({});
    const s1b = step({});
    const s2 = step({ requestId: "q2", status: "done", output: "out", settings: { a: 1 } });
    const solo = step({ requestId: "q3", runId: null, nodeId: "solo", status: "failed", error: "boom" });
    const s3 = step({ requestId: "q4", nodeId: "n2", kind: "image", status: "done", output: "att-1" });
    store.attachDelivery(s1.id, "d1", at(5));
    store.attachTurn(s1.id, "turn-1", at(6));
    const kept = store.keepAgentAnswer(s1.id, "d1", "partial", at(7));
    const replaced = store.replaceDelivery(s1.id, "d1", "d2", at(8));
    store.recordUsedSettings(s2.id, { b: 2 } as never);
    const approval = store.awaitApproval(s2.id, at(9));
    const settled = [
      store.settleStep(s1.id, { status: "done", output: "final" }, at(10)),
      store.settleStep(s1.id, { status: "failed" }, at(11)),
    ];
    store.addOutput({ stepId: s1.id, connectionId: "c1", placeId: "p1", text: "hi" }, at(12));
    const claimed = [store.claimOutput(s1.id, at(13)), store.claimOutput(s1.id, at(14))];
    store.endOutput(s1.id, "sent", null, at(15));
    store.addWebhookReceipt({
      workflowId: "w1",
      nodeId: "t1",
      deliveryId: "dl1",
      status: "started",
      reason: null,
      runId: first.run.id,
      receivedAt: at(16).toISOString(),
    });
    const receipt = store.hasWebhookReceipt({
      workflowId: "w1",
      nodeId: "t1",
      deliveryId: "dl1",
      receivedAt: at(17).toISOString(),
    });
    const stopped = [
      store.setRunStatus(first.run.id, "failed", "x", at(20)),
      store.setRunStatus(first.run.id, "done", null, at(21)),
    ];
    const reopened = store.reopenRun(first.run.id, at(22));
    return [
      first,
      again,
      second,
      withCallback,
      s1,
      s1b,
      s2,
      solo,
      s3,
      kept,
      replaced,
      approval,
      settled,
      claimed,
      receipt,
      stopped,
      reopened,
      store.run(first.run.id),
      store.handoffSource(first.run.id),
      store.handoffSource(solo.id),
      store.handoffSource("none"),
      store.openRuns(),
      [...store.unreadableOpenRunIds()],
      store.steps(first.run.id),
      store.step(s1.id),
      store.earlierAttempts(s1, 5),
      store.runningAgentStep("d2"),
      store.openSteps(),
      store.latestDone("w1"),
      store.latestSettled("w1"),
      store.mediaOutputs(),
      store.output(s1.id),
      store.page("w1", undefined, 1, (x) => x),
      store.page("w1", "2026-10-01T08:00:00.000Z|zzz", 5, (x) => x),
    ];
  }

  /** The composite start (run + version + reused step + GitHub run and delivery) and the GitHub store, like `begin`. */
  function githubWork(database: CodeBotDatabase): unknown[] {
    let counter = 0;
    const createId = () => `rid-${String(++counter).padStart(4, "0")}`;
    const runs = new WorkflowRunStore({ database, createId });
    const versions = new WorkflowStore({ database, createId, nextDueAt: (() => null) as never });
    const github = new WorkflowGitHubStore({ database });
    const at = (minutes: number) => new Date(Date.parse(AT) + minutes * 60_000);
    database.connection
      .prepare(
        "INSERT INTO workflows (workflow_id, title, paused, created_at, updated_at) VALUES ('w1', 'One', 0, ?, ?)",
      )
      .run(AT, AT);
    database.connection
      .prepare(
        "INSERT INTO workflow_nodes (workflow_id, node_id, position, kind, x, y, fields_json) VALUES ('w1', 't1', 0, 'trigger', 0, 0, '{}')",
      )
      .run();
    const item = { repository: "o/r", number: 7, pullRequest: true, title: "T" };
    const start = (key: string, revision: number, when: Date) => {
      const g = { nodes: [node("t1", "trigger", 0, { trigger: "manual" })], edges: [], strokes: [] };
      const reused = (runId: string) => ({
        workflowId: "w1",
        runId,
        nodeId: "n1",
        kind: "llm" as const,
        requestId: `${runId}:n1:reused`,
        agentId: null,
        status: "done" as const,
        input: "in",
        settings: null,
        sources: null,
        output: "old",
        branch: null,
      });
      const delivery = (runId: string) => ({
        workflowId: "w1",
        nodeId: "t1",
        deliveryId: key,
        event: "pr.opened" as const,
        item,
        receivedAt: when.toISOString(),
        outcome: "started" as const,
        reason: null,
        runId,
        payload: null,
        causedByBot: true,
      });
      return runs.startRun(
        {
          workflowId: "w1",
          triggerNodeId: "t1",
          fromNodeId: null,
          source: "github",
          scheduledFor: null,
          idempotencyKey: key,
          revision,
          graph: g as never,
          payload: "p",
        },
        when,
        (run) => {
          versions.addRunVersion("w1", revision, g as never, when);
          runs.addStep(reused(run.id) as never, when);
          github.addRun({
            runId: run.id,
            workflowId: "w1",
            nodeId: "t1",
            deliveryId: key,
            item,
            causedByBot: true,
            startedAt: run.startedAt,
          });
          github.addDelivery(delivery(run.id));
        },
        (run) => [
          versions.runVersionWrite("w1", revision, g as never, when),
          runs.stepWrite(reused(run.id) as never, when),
          github.runWrite({
            runId: run.id,
            workflowId: "w1",
            nodeId: "t1",
            deliveryId: key,
            item,
            causedByBot: true,
            startedAt: run.startedAt,
          }),
          github.deliveryWrite(delivery(run.id)),
        ],
      );
    };
    const first = start("g1", 1, at(0));
    const again = start("g1", 1, at(1));
    const second = start("g2", 2, at(2));
    const waiting = {
      workflowId: "w1",
      nodeId: "t1",
      deliveryId: "dw",
      event: "pr.opened" as const,
      item: { ...item, number: 9 },
      receivedAt: at(3).toISOString(),
      outcome: "waiting" as const,
      reason: null,
      runId: null,
      payload: "{}",
      causedByBot: false,
    };
    github.addDelivery(waiting);
    github.addOffline(
      [
        { workflowId: "w1", nodeId: "t1", event: "pr.opened" },
        { workflowId: "w1", nodeId: "t1", event: "pr.opened" },
      ],
      at(10),
      at(11),
    );
    const early = {
      hasDelivery: [github.hasDelivery("w1", "t1", "g1"), github.hasDelivery("w1", "t1", "nope")],
      open: github.runOpen("w1", item),
      busy: github.itemBusy("w1", { repository: "o/r", number: 9 }),
      bots: github.botRunsSince(item, at(-5)),
      item: github.runItem(first.run.id),
      nextWaiting: github.nextWaiting("w1", { repository: "o/r", number: 9 }),
      waiting: github.waiting("w1"),
      waitingWorkflows: github.waitingWorkflows(),
    };
    github.startAction(
      {
        actionKey: "k1",
        workflowId: "w1",
        runId: null,
        stepId: "s1",
        repository: "o/r",
        number: 7,
        action: "comment",
        objectKeys: ["a", "b"],
      } as never,
      at(12),
    );
    const sending = [
      github.selfCaused("w1", item, null, at(0)),
      github.selfCaused("w1", item, "a", at(0)),
      github.action("k1"),
    ];
    github.finishAction("k1", null, ["a", "b", "c"], at(13));
    const done = [github.action("k1"), github.selfCaused("w1", { ...item, number: 8 }, "c", at(0))];
    github.dropAction("k1");
    github.endWaiting(waiting, { reason: "filter" });
    return [first, again, second, early, sending, done, github.action("k1"), github.history("w1")];
  }

  function runTables(database: CodeBotDatabase): unknown {
    const all = (sql: string) => database.connection.prepare(sql).all();
    return {
      workflows: all("SELECT workflow_id, next_run_number FROM workflows"),
      runs: all("SELECT * FROM workflow_runs ORDER BY run_id"),
      steps: all("SELECT * FROM workflow_steps ORDER BY step_id"),
      receipts: all("SELECT * FROM workflow_webhook_receipts ORDER BY receipt_id"),
      outputs: all("SELECT * FROM workflow_output_deliveries ORDER BY step_id"),
    };
  }

  it("(a) run store: every statement goes to Rust and matches a TS-only copy", async () => {
    const ts = await open(newDir(), false);
    const rs = await open(newDir(), true);
    try {
      setWorkflowsRust(null);
      const expected = runWork(ts);
      setWorkflowsRust(rust);
      const actual = runWork(rs);
      for (const method of ["q", "startRunWith", "addStep", "addReceipt"])
        expect(calls).toContain(`db:workflows.${method}`);
      expect(renamed(actual)).toEqual(renamed(expected));
      expect(renamed(runTables(rs))).toEqual(renamed(runTables(ts)));
    } finally {
      ts.close();
      rs.close();
    }
  });

  it("(b) run store inside a TS transaction stays in TS and rolls back", async () => {
    const database = await open(newDir(), true);
    try {
      database.connection
        .prepare(
          "INSERT INTO workflows (workflow_id, title, paused, created_at, updated_at) VALUES ('w1', 'One', 0, ?, ?)",
        )
        .run(AT, AT);
      const store = new WorkflowRunStore({ database });
      setWorkflowsRust(rust);
      const rollback = new Error("undo");
      expect(() =>
        withTransaction(database.connection, () => {
          store.startRun(
            {
              workflowId: "w1",
              triggerNodeId: null,
              fromNodeId: null,
              source: "manual",
              scheduledFor: null,
              idempotencyKey: "k",
              revision: 1,
              graph: graph as never,
              payload: null,
            },
            new Date(AT),
          );
          expect(store.openRuns()).toHaveLength(1);
          throw rollback;
        }),
      ).toThrow(rollback);
      expect(calls).toEqual([]);
      expect(store.openRuns()).toEqual([]);
    } finally {
      database.close();
    }
  });

  function githubTables(database: CodeBotDatabase): unknown {
    const all = (sql: string) => database.connection.prepare(sql).all();
    return {
      runs: all("SELECT * FROM workflow_runs ORDER BY run_id"),
      steps: all("SELECT * FROM workflow_steps ORDER BY step_id"),
      versions: all("SELECT * FROM workflow_versions ORDER BY version_id"),
      deliveries: all("SELECT * FROM workflow_github_deliveries ORDER BY workflow_id, node_id, delivery_id"),
      githubRuns: all("SELECT * FROM workflow_github_runs ORDER BY run_id"),
      actions: all("SELECT * FROM workflow_github_actions ORDER BY action_key"),
    };
  }

  it("(a) GitHub store and composite start: go to Rust, equal a TS-only copy, take an id only for a new run", async () => {
    const ts = await open(newDir(), false);
    const rs = await open(newDir(), true);
    try {
      setWorkflowsRust(null);
      const expected = githubWork(ts);
      setWorkflowsRust(rust);
      const actual = githubWork(rs);
      for (const method of ["startRunWith", "ghAddDelivery", "ghAddOffline", "ghEndWaiting", "q"])
        expect(calls).toContain(`db:workflows.${method}`);
      expect(renamed(actual)).toEqual(renamed(expected));
      expect(renamed(githubTables(rs))).toEqual(renamed(githubTables(ts)));
    } finally {
      ts.close();
      rs.close();
    }
  });

  it("(b) a composite start inside a TS transaction stays in TS and rolls back", async () => {
    const database = await open(newDir(), true);
    try {
      setWorkflowsRust(rust);
      const rollback = new Error("undo");
      expect(() =>
        withTransaction(database.connection, () => {
          githubWork(database);
          throw rollback;
        }),
      ).toThrow(rollback);
      expect(calls).toEqual([]);
      expect(database.connection.prepare("SELECT COUNT(*) AS n FROM workflow_github_runs").get()).toEqual({ n: 0 });
    } finally {
      database.close();
    }
  });

  it("(c) GitHub store, switch off: no Rust call", async () => {
    const database = await open(newDir(), true);
    try {
      setWorkflowsRust(null);
      githubWork(database);
      expect(calls).toEqual([]);
    } finally {
      database.close();
    }
  });

  it("(c) run store, switch off: no Rust call", async () => {
    const database = await open(newDir(), true);
    try {
      setWorkflowsRust(null);
      runWork(database);
      expect(calls).toEqual([]);
    } finally {
      database.close();
    }
  });

  it("(a) switch on, outside a transaction: calls go to Rust and match a TS-only copy", async () => {
    const ts = await open(newDir(), false);
    const rs = await open(newDir(), true);
    try {
      setWorkflowsRust(null);
      const expected = work(ts);
      setWorkflowsRust(rust);
      const actual = work(rs);
      for (const method of [
        "create",
        "rename",
        "setPaused",
        "saveGraph",
        "restore",
        "addRunVersion",
        "remove",
        "dueTriggers",
        "summaries",
      ])
        expect(calls).toContain(`db:workflows.${method}`);
      expect(actual).toEqual(expected);
      expect(tables(rs)).toEqual(tables(ts));
    } finally {
      ts.close();
      rs.close();
    }
  });

  it("(b) switch on, inside a TS transaction: falls back to TS, no hang, rollback undoes the write", async () => {
    const database = await open(newDir(), true);
    try {
      const store = makeStore(database);
      setWorkflowsRust(rust);
      const started = Date.now();
      const rollback = new Error("undo");
      expect(() =>
        withTransaction(database.connection, () => {
          store.create({ title: "Inside", graph: graph as never }, new Date(AT));
          expect(store.list()).toHaveLength(1);
          throw rollback;
        }),
      ).toThrow(rollback);
      expect(calls).toEqual([]);
      expect(Date.now() - started).toBeLessThan(2_000);
      expect(store.list()).toEqual([]);
      expect(calls).toEqual(["db:workflows.summaries"]);
    } finally {
      database.close();
    }
  });

  it("(c) switch off: every call stays in TS", async () => {
    const database = await open(newDir(), true);
    try {
      setWorkflowsRust(null);
      work(database);
      expect(calls).toEqual([]);
    } finally {
      database.close();
    }
  });
});
