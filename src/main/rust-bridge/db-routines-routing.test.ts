// @vitest-environment node
// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: replies are plain JSON.
// biome-ignore-all lint/plugin: results cross the bridge as generic JSON.
// CODEBOT_RUST_DB_ROUTINES: the routine store calls the Rust helper only when the switch is on AND the TS connection is
// not inside a transaction (same rule as threads). (a) on, outside a transaction: calls reach Rust and the results and
// tables equal a TS-only copy; (b) on, inside a TS transaction: TS runs, no Rust call, no hang, a rollback undoes the
// write; (c) off: nothing reaches Rust. Skipped when the helper is not built.
import { existsSync, mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { Effect } from "effect";
import { afterAll, afterEach, beforeAll, describe, expect, it, vi } from "vitest";
import { AgentRoutineStore } from "../../backend/agent-routine-store";
import { ChannelStore } from "../../backend/channel-store";
import { CodeBotDatabase } from "../../backend/codebot-database";
import { setRoutinesRust } from "../../backend/database/routines-route";
import { withTransaction } from "../../backend/database/sqlite-transaction";
import { WebhookRouteStore } from "../../backend/webhook-route-store";
import { createSyncRustDb, resolveMainDbBinary, type SyncRustDb } from "./db-sync";

// Ids made with `randomUUID` are counters; the two databases get different ones, so results are compared after
// renaming each id by order of first appearance.
vi.mock("node:crypto", async (importOriginal) => {
  const original = await importOriginal<typeof import("node:crypto")>();
  let counter = 0;
  return { ...original, randomUUID: () => `uuid-${String(++counter).padStart(6, "0")}` };
});

const binary = resolveMainDbBinary();
const AT = "2026-10-01T08:00:00.000Z";

function normalize(value: unknown): unknown {
  const ids = new Map<string, string>();
  const text = JSON.stringify(value ?? null).replace(/uuid-\d{6}/g, (id) => {
    if (!ids.has(id)) ids.set(id, `id${ids.size + 1}`);
    return ids.get(id) ?? id;
  });
  return JSON.parse(text);
}

async function openDatabase(dir: string, helper: SyncRustDb | null): Promise<CodeBotDatabase> {
  helper?.call("db:init", { userData: dir, appVersion: "test" });
  const database = new CodeBotDatabase(dir);
  await Effect.runPromise(database.initialize());
  const agent = { id: "a1", name: "Alpha", model: "gpt-5", threadId: "th1", updatedAt: AT, provider: "codex" };
  database.replaceAgents("roster:1", [agent] as never, "agents.synced");
  return database;
}

function tables(database: CodeBotDatabase): unknown {
  const all = (sql: string) => database.connection.prepare(sql).all();
  return normalize({
    routines: all("SELECT * FROM projection_agent_routines ORDER BY name"),
    triggers: all("SELECT * FROM projection_routine_triggers ORDER BY created_at, schedule_json"),
    runs: all("SELECT * FROM projection_routine_runs ORDER BY created_at, scheduled_for"),
    events: all(
      "SELECT sequence, aggregate_type, event_type, payload_json FROM orchestration_events WHERE aggregate_type LIKE '%routine%' ORDER BY sequence",
    ),
  });
}

describe.skipIf(!existsSync(binary))("routine store routing rule (CODEBOT_RUST_DB_ROUTINES)", () => {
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
    const dir = mkdtempSync(join(tmpdir(), "codebot-routines-route-"));
    dirs.push(dir);
    return dir;
  };

  beforeAll(() => {
    vi.useFakeTimers({ toFake: ["Date"] });
    vi.setSystemTime(new Date(AT));
  });

  afterEach(() => {
    setRoutinesRust(null);
    calls = [];
  });

  afterAll(() => {
    vi.useRealTimers();
    helper?.close();
    for (const dir of dirs) rmSync(dir, { recursive: true, force: true });
  });

  function startHelper(dir: string): void {
    helper?.close();
    helper = createSyncRustDb({ binary, env: { CODEBOT_USER_DATA: dir, CODEBOT_RUST_DB_ROUTINES: "1" } });
  }

  const input = {
    agentId: "a1",
    name: "Morning",
    instruction: "Say hi",
    active: true,
    timezone: "UTC",
    schedule: { kind: "daily", time: "09:00" },
  } as const;

  function work(database: CodeBotDatabase): unknown[] {
    const store = new AgentRoutineStore(database);
    const routine = store.create(input as never, new Date(AT));
    vi.setSystemTime(new Date("2026-10-01T09:05:00.000Z"));
    const now = new Date();
    const due = store.due(now);
    const first = due[0];
    if (!first) throw new Error("expected a due routine");
    const run = store.createRun(routine, first.triggerId, "scheduled", first.nextRunAt);
    const attached = store.attachDelivery(run.id, "d1");
    const running = store.updateRunStatus(run.id, "running");
    store.advanceTrigger(routine.id, first.triggerId, "2026-10-02T09:00:00.000Z");
    vi.setSystemTime(new Date(AT));
    return [
      routine,
      due,
      run,
      attached,
      running,
      store.activeRuns("a1", routine.id),
      store.listRuns("a1", routine.id),
      store.runForDelivery("d1"),
      store.nextDueAt(),
      store.get("a1", routine.id),
      store.list("a1"),
    ];
  }

  it("(a) switch on, outside a transaction: calls go to Rust and match a TS-only copy", async () => {
    const tsDatabase = await openDatabase(newDir(), null);
    const rsDir = newDir();
    startHelper(rsDir);
    const rsDatabase = await openDatabase(rsDir, helper);
    try {
      setRoutinesRust(null);
      const expected = work(tsDatabase);
      vi.setSystemTime(new Date(AT));
      setRoutinesRust(rust);
      const actual = work(rsDatabase);
      for (const method of [
        "create",
        "due",
        "createRun",
        "attachHandle",
        "updateRunStatus",
        "advanceTrigger",
        "nextDueAt",
        "get",
        "list",
      ])
        expect(calls).toContain(`db:routines.${method}`);
      expect(normalize(actual)).toEqual(normalize(expected));
      expect(tables(rsDatabase)).toEqual(tables(tsDatabase));
    } finally {
      tsDatabase.close();
      rsDatabase.close();
    }
  });

  function webhookWork(database: CodeBotDatabase): unknown[] {
    const store = new AgentRoutineStore(database);
    const webhook = {
      kind: "webhook" as const,
      eventType: "push",
      filters: [{ pointer: "/a", value: 1 }],
      secretCiphertext: "sealed",
    };
    const record = store.saveRecord(
      "a1",
      undefined,
      { name: "Hook", instruction: "Do", active: true, timezone: "UTC", trigger: webhook },
      new Date(AT),
    );
    const event = (deliveryId: string, data: unknown) =>
      ({ deliveryId, eventType: "push", data, occurredAt: AT, receivedAt: AT }) as never;
    return [
      record,
      store.receiveWebhook("a1", record.id, event("d1", { a: 1 })),
      store.receiveWebhook("a1", record.id, event("d1", { a: 1 })),
      store.receiveWebhook("a1", record.id, event("d2", { a: 2 })),
      store.receiveWebhook("a1", "missing", event("d3", {})),
      store.saveRecord(
        "a1",
        record.id,
        {
          name: "Hook",
          instruction: "Do",
          active: true,
          timezone: "UTC",
          trigger: { kind: "schedule", schedule: { kind: "daily", time: "09:00" } },
        },
        new Date(AT),
      ),
      store.listRecords("a1"),
    ];
  }

  it("(a) save and receive webhooks go to Rust and match a TS-only copy", async () => {
    const tsDatabase = await openDatabase(newDir(), null);
    const rsDir = newDir();
    startHelper(rsDir);
    const rsDatabase = await openDatabase(rsDir, helper);
    try {
      setRoutinesRust(null);
      const expected = webhookWork(tsDatabase);
      setRoutinesRust(rust);
      const actual = webhookWork(rsDatabase);
      expect(calls).toContain("db:routines.save");
      expect(calls).toContain("db:routines.receiveWebhook");
      expect(normalize(actual)).toEqual(normalize(expected));
      const rows = (database: CodeBotDatabase) =>
        normalize({
          webhooks: database.connection
            .prepare("SELECT event_type, filters_json, secret_ciphertext FROM projection_routine_webhooks")
            .all(),
          receipts: database.connection
            .prepare("SELECT delivery_id, status, reason FROM projection_webhook_receipts ORDER BY delivery_id")
            .all(),
          revocations: database.connection
            .prepare("SELECT COUNT(*) AS n FROM projection_webhook_route_revocations")
            .all(),
          runs: database.connection.prepare("SELECT run_kind, run_source, status FROM projection_routine_runs").all(),
        });
      expect(rows(rsDatabase)).toEqual(rows(tsDatabase));
    } finally {
      tsDatabase.close();
      rsDatabase.close();
    }
  });

  function startupWork(database: CodeBotDatabase): unknown[] {
    const store = new AgentRoutineStore(database);
    const routine = store.create(input as never, new Date(AT));
    database.connection
      .prepare("UPDATE projection_routine_triggers SET next_run_at = ?")
      .run("2026-10-01T09:00:00.000Z");
    vi.setSystemTime(new Date("2026-10-05T10:00:00.000Z"));
    store.skipMissed(new Date());
    const ids = store.importRuns("a1", routine.id, [
      {
        kind: "manual",
        source: "test",
        scheduledFor: AT,
        routineName: "Morning",
        instruction: "Say hi",
        status: "failed",
        error: "x",
        createdAt: AT,
        updatedAt: AT,
      },
    ]);
    vi.setSystemTime(new Date(AT));
    return [ids.length, store.listRuns("a1", routine.id, 50, true), store.get("a1", routine.id)];
  }

  it("(a) skipMissed and importRuns go to Rust and match a TS-only copy", async () => {
    const tsDatabase = await openDatabase(newDir(), null);
    const rsDir = newDir();
    startHelper(rsDir);
    const rsDatabase = await openDatabase(rsDir, helper);
    try {
      setRoutinesRust(null);
      const expected = startupWork(tsDatabase);
      setRoutinesRust(rust);
      const actual = startupWork(rsDatabase);
      expect(calls).toContain("db:routines.skipMissed");
      expect(calls).toContain("db:routines.importRuns");
      expect(normalize(actual)).toEqual(normalize(expected));
      expect(tables(rsDatabase)).toEqual(tables(tsDatabase));
    } finally {
      tsDatabase.close();
      rsDatabase.close();
    }
  });

  const SEED = [
    "INSERT INTO projection_agent_routines (routine_id, agent_id, name, instruction, active, timezone, created_at, updated_at, last_event_sequence) VALUES ('r1', 'a1', 'n', 'x', 1, 'UTC', '2026-10-01T08:00:00.000Z', '2026-10-01T08:00:00.000Z', 0)",
    "INSERT INTO projection_routine_webhooks (routine_id, route_id, event_type, filters_json, secret_ciphertext, url, created_at, updated_at, last_event_sequence) VALUES ('r1', 'route-1', 'push', '[]', 's1', NULL, '2026-10-01T08:00:00.000Z', '2026-10-01T08:00:00.000Z', 0)",
    "INSERT INTO projection_routine_runs (run_id, routine_id, agent_id, trigger_id, run_kind, scheduled_for, routine_name, instruction, delivery_id, status, created_at, updated_at, last_event_sequence) VALUES ('run1', 'r1', 'a1', NULL, 'manual', '2026-10-01T10:00:00.000Z', 'n', 'x', 'd1', 'failed', '2026-10-01T10:00:00.000Z', '2026-10-01T10:00:00.000Z', 0)",
    "INSERT INTO projection_webhook_receipts (receipt_id, owner_kind, routine_id, delivery_id, event_type, status, reason, run_id, received_at) VALUES ('ra1', 'agent', 'r1', 'x1', 'push', 'started', NULL, 'run1', '2026-10-01T10:00:00.000Z')",
    "INSERT INTO projection_webhook_route_revocations (route_id, created_at) VALUES ('old-1', '2026-10-01T09:00:00.000Z')",
    "INSERT INTO projection_channels (channel_id, channel_json) VALUES ('c1', '{}')",
    "INSERT INTO projection_channel_routines (routine_id, channel_id, name, instruction, active, timezone, created_at, updated_at, last_event_sequence) VALUES ('cr1', 'c1', 'n', 'x', 1, 'UTC', '2026-10-01T08:00:00.000Z', '2026-10-01T08:00:00.000Z', 0)",
    "INSERT INTO projection_channel_routine_webhooks (routine_id, route_id, event_type, filters_json, secret_ciphertext, url, created_at, updated_at, last_event_sequence) VALUES ('cr1', 'route-c1', 'push', '[]', 'sc', NULL, '2026-10-01T08:00:00.000Z', '2026-10-01T08:00:00.000Z', 0)",
    "INSERT INTO projection_channel_messages (channel_id, message_id, sequence, message_json) VALUES ('c1', 'm1', 1, '{}')",
  ];

  function seed(database: CodeBotDatabase): void {
    for (const sql of SEED) database.connection.exec(sql);
  }

  function channelTables(database: CodeBotDatabase): unknown {
    const all = (sql: string) => database.connection.prepare(sql).all();
    return normalize({
      channels: all("SELECT * FROM projection_channels"),
      routines: all("SELECT routine_id FROM projection_channel_routines"),
      messages: all("SELECT * FROM projection_channel_messages"),
      webhooks: all("SELECT route_id FROM projection_channel_routine_webhooks"),
      agentWebhooks: all("SELECT route_id, url, secret_ciphertext FROM projection_routine_webhooks"),
      receipts: all("SELECT receipt_id FROM projection_webhook_receipts"),
      revocations: all("SELECT route_id FROM projection_webhook_route_revocations ORDER BY route_id"),
      events: all("SELECT aggregate_type, event_type FROM orchestration_events ORDER BY sequence"),
    });
  }

  function extrasWork(database: CodeBotDatabase): unknown[] {
    const store = new AgentRoutineStore(database);
    const routes = new WebhookRouteStore(database);
    const rows = store as unknown as {
      queuedRunRows(): unknown;
      openRunRows(owner: string): unknown;
      failedRunRowsForHandles(owner: string, handles: string[]): unknown;
      ownersWithOpenRuns(): unknown;
    };
    const found = routes.find("route-1");
    routes.setUrl("route-1", "https://relay.example/r1");
    routes.rotateSecret({ kind: "agent", id: "a1" }, "r1", "sealed-new", new Date(AT));
    const replaced = routes.replaceRouteId("route-c1", new Date(AT));
    const out = [
      found,
      replaced,
      routes.list(),
      routes.pendingRevocations(),
      routes.listReceipts("agent", "r1", 10),
      rows.queuedRunRows(),
      rows.openRunRows("a1"),
      rows.failedRunRowsForHandles("a1", ["d1"]),
      rows.ownersWithOpenRuns(),
      store.pauseForAgentsHiddenBeforeWork(["a1"], new Date(AT)),
      store.pauseForAgentsHiddenBeforeWork(["a1"], new Date(AT)),
    ];
    routes.clearRevocation("old-1");
    new ChannelStore(database).delete("c1", "op-1");
    return out;
  }

  it("(a) route store, run queries, hidden-agent pause and channel delete go to Rust and match TS", async () => {
    const tsDatabase = await openDatabase(newDir(), null);
    const rsDir = newDir();
    startHelper(rsDir);
    const rsDatabase = await openDatabase(rsDir, helper);
    try {
      seed(tsDatabase);
      seed(rsDatabase);
      setRoutinesRust(null);
      const expected = extrasWork(tsDatabase);
      setRoutinesRust(rust);
      const actual = extrasWork(rsDatabase);
      for (const method of [
        "routeFind",
        "routeList",
        "routeSetUrl",
        "routeReplaceId",
        "routeRotateSecret",
        "routePendingRevocations",
        "routeClearRevocation",
        "routeListReceipts",
        "queuedRuns",
        "openRuns",
        "failedRunsForHandles",
        "ownersWithOpenRuns",
        "pauseHiddenAgents",
        "deleteChannel",
      ])
        expect(calls).toContain(`db:routines.${method}`);
      expect(normalize(actual)).toEqual(normalize(expected));
      expect(channelTables(rsDatabase)).toEqual(channelTables(tsDatabase));
      expect(tables(rsDatabase)).toEqual(tables(tsDatabase));
    } finally {
      tsDatabase.close();
      rsDatabase.close();
    }
  });

  it("(b) channel delete inside a TS transaction stays in TS, rolls back, and does not hang", async () => {
    const dir = newDir();
    startHelper(dir);
    const database = await openDatabase(dir, helper);
    try {
      seed(database);
      setRoutinesRust(rust);
      const channels = new ChannelStore(database);
      const routes = new WebhookRouteStore(database);
      const started = Date.now();
      const rollback = new Error("undo");
      expect(() =>
        withTransaction(database.connection, () => {
          channels.delete("c1", "op-1");
          routes.setUrl("route-1", "https://relay.example/x");
          expect(routes.find("route-1")?.url).toBe("https://relay.example/x");
          throw rollback;
        }),
      ).toThrow(rollback);
      expect(calls).toEqual([]);
      expect(Date.now() - started).toBeLessThan(2_000);
      expect(database.connection.prepare("SELECT channel_id FROM projection_channels").all()).toHaveLength(1);
      expect(routes.find("route-1")?.url).toBeNull();
    } finally {
      database.close();
    }
  });

  it("(c) switch off: route store and channel delete stay in TS", async () => {
    const dir = newDir();
    startHelper(dir);
    const database = await openDatabase(dir, helper);
    try {
      seed(database);
      setRoutinesRust(null);
      extrasWork(database);
      expect(calls).toEqual([]);
    } finally {
      database.close();
    }
  });

  it("(b) switch on, inside a TS transaction: falls back to TS, no hang, rollback undoes the write", async () => {
    const dir = newDir();
    startHelper(dir);
    const database = await openDatabase(dir, helper);
    try {
      const store = new AgentRoutineStore(database);
      setRoutinesRust(rust);
      const started = Date.now();
      const rollback = new Error("undo");
      expect(() =>
        withTransaction(database.connection, () => {
          store.create(input as never, new Date(AT));
          expect(store.list("a1")).toHaveLength(1);
          throw rollback;
        }),
      ).toThrow(rollback);
      expect(calls).toEqual([]);
      expect(Date.now() - started).toBeLessThan(2_000);
      expect(store.list("a1")).toEqual([]);
      expect(calls).toEqual(["db:routines.list"]);
      withTransaction(database.connection, () => {
        store.create(input as never, new Date(AT));
      });
      expect(calls).toEqual(["db:routines.list"]);
      expect(store.list("a1")).toHaveLength(1);
    } finally {
      database.close();
    }
  });

  it("(c) switch off: every call stays in TS", async () => {
    const dir = newDir();
    startHelper(dir);
    const database = await openDatabase(dir, helper);
    try {
      setRoutinesRust(null);
      work(database);
      expect(calls).toEqual([]);
    } finally {
      database.close();
    }
  });
});
