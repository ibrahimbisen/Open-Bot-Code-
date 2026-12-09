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
