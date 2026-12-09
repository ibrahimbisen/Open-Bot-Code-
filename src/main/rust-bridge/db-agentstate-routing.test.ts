// @vitest-environment node
// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: replies are plain JSON.
// biome-ignore-all lint/plugin: results cross the bridge as generic JSON.
// CODEBOT_RUST_DB_AGENTSTATE: the agent-state stores call the Rust helper only when the switch is on AND the TS
// connection is not inside a transaction. (a) on, outside: calls reach Rust and results and rows equal a TS-only copy;
// (b) on, inside a TS transaction: TS runs, no Rust call, no hang, rollback works; (c) off: nothing reaches Rust.
import { existsSync, mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { Effect } from "effect";
import { afterAll, afterEach, describe, expect, it, vi } from "vitest";
import { AgentThreadStore } from "../../backend/agent-threads/agent-thread-store";
import { AgentWaitLimitError, AgentWaitStore } from "../../backend/agent-waits/agent-wait-store";
import { CodeBotDatabase } from "../../backend/codebot-database";
import { setAgentStateRust } from "../../backend/database/agentstate-route";
import { withTransaction } from "../../backend/database/sqlite-transaction";
import { createSyncRustDb, resolveMainDbBinary, type SyncRustDb } from "./db-sync";

const binary = resolveMainDbBinary();

/** Ids made with `randomUUID` and wall-clock times differ between two runs; compare their shape and first appearance. */
function normalize(value: unknown): unknown {
  const ids = new Map<string, string>();
  const text = JSON.stringify(value ?? null)
    .replace(/\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}\.\d{3}Z/g, "<time>")
    .replace(/[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}/g, (id) => {
      if (!ids.has(id)) ids.set(id, `id${ids.size + 1}`);
      return ids.get(id) ?? id;
    });
  return JSON.parse(text);
}

describe.skipIf(!existsSync(binary))("agent state routing rule (CODEBOT_RUST_DB_AGENTSTATE)", () => {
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
    const dir = mkdtempSync(join(tmpdir(), "codebot-agentstate-route-"));
    dirs.push(dir);
    return dir;
  };

  afterEach(() => {
    setAgentStateRust(null);
    calls = [];
  });

  afterAll(() => {
    helper?.close();
    for (const dir of dirs) rmSync(dir, { recursive: true, force: true });
  });

  async function open(dir: string, withHelper: boolean): Promise<CodeBotDatabase> {
    if (withHelper) {
      helper?.close();
      helper = createSyncRustDb({ binary, env: { CODEBOT_USER_DATA: dir, CODEBOT_RUST_DB_AGENTSTATE: "1" } });
      helper.call("db:init", { userData: dir, appVersion: "test" });
    }
    const database = new CodeBotDatabase(dir);
    await Effect.runPromise(database.initialize());
    return database;
  }

  function waitStore(database: CodeBotDatabase): AgentWaitStore {
    let counter = 0;
    return new AgentWaitStore({
      database,
      createId: () => `wait-${String(++counter).padStart(3, "0")}`,
      now: () => new Date("2026-11-01T08:00:00.000Z"),
    });
  }

  function waitsWork(database: CodeBotDatabase): unknown[] {
    const store = waitStore(database);
    const input = (agentId: string, name: string) => ({
      agentId,
      requestMessageId: `msg-${name}`,
      requestText: `do ${name}`,
      note: name,
      routineId: null,
    });
    const first = store.open(input("a", "build"));
    store.open(input("a", "deploy"));
    store.open(input("b", "other"));
    store.markWoken("a", [first.id], "delivery-1");
    const limit: string[] = [];
    try {
      for (let index = 0; index < 25; index++) store.open(input("a", `fill-${index}`));
    } catch (error) {
      limit.push(error instanceof AgentWaitLimitError ? error.message : "wrong error");
    }
    const result = [
      store.list("a"),
      store.get("a", first.id),
      store.get("b", first.id),
      store.count("a"),
      [...store.countByAgent()],
      store.forRoutineRun("a", "routine-x"),
      store.wokenBy("delivery-1"),
      limit,
      store.delete("a", first.id),
      store.delete("a", first.id),
      store.list("b"),
    ];
    return result;
  }

  function rows(database: CodeBotDatabase): unknown {
    return database.connection.prepare("SELECT * FROM agent_waits ORDER BY wait_id").all();
  }

  /** Agents with a thread row each, so thread records can be stored (a thread row has an agent). */
  function seedAgents(database: CodeBotDatabase): void {
    const agents = ["a1", "a2"].map((id) => ({
      id,
      name: id,
      model: "gpt-5",
      threadId: `thread-${id}`,
      updatedAt: "2026-04-01T08:00:00.000Z",
      provider: "codex",
    }));
    database.replaceAgents("roster:1", agents as never, "agents.synced");
  }

  function threadsWork(database: CodeBotDatabase): unknown[] {
    // A fixed clock that moves one second per step: rows made in one millisecond would tie on `updated_at`, and the
    // tie breaks on a random id, which differs between two runs.
    vi.useFakeTimers({ toFake: ["Date"] });
    let second = 0;
    const tick = () => vi.setSystemTime(new Date(Date.UTC(2026, 10, 1, 8, 0, ++second)));
    try {
      const store = new AgentThreadStore(database);
      tick();
      const one = store.create({ agentId: "a1", origin: "user", title: "First", titleSource: "auto" });
      tick();
      const two = store.create({
        agentId: "a1",
        origin: "agent",
        title: "Second",
        titleSource: "agent",
        routineId: "r1",
      });
      tick();
      const three = store.create({ agentId: "a2", origin: "user", title: "Third", titleSource: "auto" });
      tick();
      store.rename(one.threadId, "Renamed by the user");
      store.retitle(one.threadId, "Ignored");
      store.retitle(two.threadId, "Retitled");
      tick();
      store.setOutcome(two.taskId, "completed");
      store.setError(three.taskId, "It broke");
      tick();
      store.touch(three.taskId);
      tick();
      store.close(two.taskId);
      tick();
      store.park(one.taskId);
      tick();
      store.reopen(one.taskId);
      // Random ids have no stable sort order: order a list by when its records were created.
      const created = [one.taskId, two.taskId, three.taskId];
      const rank = (id: string) => created.indexOf(id);
      const read = [
        store.task(one.taskId),
        store.taskForThread(two.threadId),
        store.threadForRoutine("a1", "r1"),
        store.list("a1"),
        store.recent("a1", null, 5),
        store.archivedPage("a1", null, 5),
        store.openTaskIds("a1"),
        // No ORDER BY in these statements: SQLite versions may scan different indexes.
        store.taskIdsForAgent("a1").sort((left, right) => rank(left) - rank(right)),
        store.threadIdsForAgent("a2"),
        store.titles("a1").sort(),
        store
          .executionThreads()
          .map((row) => row.id)
          .sort(),
        store.openExecutionThreads().map((row) => row.id),
        store.branchFor("a1", "none"),
        store.branchSource("thread-a1", "none"),
      ];
      tick();
      store.delete(one.taskId);
      store.delete("nothing");
      store.deleteForAgent("a2");
      // The created records first: random ids are numbered by first appearance when the outputs are compared.
      return [[one, two, three], ...read, store.list("a1"), store.list("a2")];
    } finally {
      vi.useRealTimers();
    }
  }

  function threadRows(database: CodeBotDatabase): unknown {
    return [
      database.connection.prepare("SELECT * FROM projection_agent_threads ORDER BY title").all(),
      database.connection
        .prepare(
          "SELECT aggregate_type, event_type, payload_json FROM orchestration_events WHERE aggregate_type LIKE 'agent-%' ORDER BY sequence",
        )
        .all(),
    ];
  }

  it("(a) switch on, outside a transaction: calls go to Rust and match a TS-only copy", async () => {
    const ts = await open(newDir(), false);
    const rs = await open(newDir(), true);
    try {
      setAgentStateRust(null);
      const expected = waitsWork(ts);
      setAgentStateRust(rust);
      const actual = waitsWork(rs);
      for (const method of [
        "list",
        "get",
        "open",
        "count",
        "countByAgent",
        "delete",
        "forRoutineRun",
        "markWoken",
        "wokenBy",
      ])
        expect(calls).toContain(`db:agentstate.waits.${method}`);
      expect(actual).toEqual(expected);
      expect(rows(rs)).toEqual(rows(ts));
    } finally {
      ts.close();
      rs.close();
    }
  });

  it("(a2) thread records: calls go to Rust and match a TS-only copy", async () => {
    const ts = await open(newDir(), false);
    const rs = await open(newDir(), true);
    try {
      seedAgents(ts);
      seedAgents(rs);
      setAgentStateRust(null);
      const expected = threadsWork(ts);
      setAgentStateRust(rust);
      const actual = threadsWork(rs);
      for (const method of ["create", "rename", "setOutcome", "close", "list", "recent", "delete", "deleteForAgent"])
        expect(calls).toContain(`db:agentstate.threads.${method}`);
      expect(normalize(actual)).toEqual(normalize(expected));
      expect(normalize(threadRows(rs))).toEqual(normalize(threadRows(ts)));
    } finally {
      ts.close();
      rs.close();
    }
  });

  it("(b) switch on, inside a TS transaction: falls back to TS, no hang, rollback undoes the write", async () => {
    const database = await open(newDir(), true);
    try {
      const store = waitStore(database);
      setAgentStateRust(rust);
      const started = Date.now();
      const rollback = new Error("undo");
      expect(() =>
        withTransaction(database.connection, () => {
          store.open({ agentId: "a", requestMessageId: "m", requestText: "t", note: "n", routineId: null });
          expect(store.list("a")).toHaveLength(1);
          throw rollback;
        }),
      ).toThrow(rollback);
      expect(calls).toEqual([]);
      expect(Date.now() - started).toBeLessThan(2_000);
      expect(store.list("a")).toEqual([]);
      expect(calls).toEqual(["db:agentstate.waits.list"]);
    } finally {
      database.close();
    }
  });

  it("(b2) thread records inside a TS transaction: TS runs on the open transaction", async () => {
    const database = await open(newDir(), true);
    try {
      seedAgents(database);
      const store = new AgentThreadStore(database);
      setAgentStateRust(rust);
      const rollback = new Error("undo");
      expect(() =>
        withTransaction(database.connection, () => {
          const created = store.create({ agentId: "a1", origin: "user", title: "Inside", titleSource: "auto" });
          expect(store.task(created.taskId)?.title).toBe("Inside");
          throw rollback;
        }),
      ).toThrow(rollback);
      expect(calls).toEqual([]);
      expect(store.list("a1")).toEqual([]);
      expect(calls).toEqual(["db:agentstate.threads.list"]);
    } finally {
      database.close();
    }
  });

  it("(c) switch off: every call stays in TS", async () => {
    const database = await open(newDir(), true);
    try {
      setAgentStateRust(null);
      waitsWork(database);
      seedAgents(database);
      threadsWork(database);
      expect(calls).toEqual([]);
    } finally {
      database.close();
    }
  });
});
