// @vitest-environment node
// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: test data and replies are plain JSON.
// biome-ignore-all lint/plugin: generic JSON rows.
// Memory, roster and usage use the same rule as threads: a call goes to the Rust helper only when the area switch is on
// AND the TS connection is not inside a transaction (database/area-route.ts). For each area: (a) switch on, outside a
// transaction: calls reach Rust and the result equals a TS-only copy; (b) switch on, inside a TS transaction: TS runs,
// no Rust call, no hang, a rollback undoes the write (memory: also the composite `commitRemember`, which must take the
// full TS path); (c) switch off: nothing reaches Rust. Skipped when the helper is not built.
import { existsSync, mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { Effect } from "effect";
import { afterAll, afterEach, describe, expect, it } from "vitest";
import {
  commitRemember,
  createAgentMemoryBackend,
  setAgentMemoryBackendFactory,
} from "../../backend/agent-memory-backend";
import { CodeBotDatabase } from "../../backend/codebot-database";
import { setAgentRosterBackendFactory } from "../../backend/database/agent-roster-backend";
import { setAgentUsageBackend, type UsageSample } from "../../backend/database/agent-usage";
import { withTransaction } from "../../backend/database/sqlite-transaction";
import { RustAgentMemoryStore } from "./db-memory";
import { RustAgentRoster } from "./db-roster";
import { createSyncRustDb, resolveMainDbBinary, type SyncRustDb } from "./db-sync";
import { RustAgentUsage } from "./db-usage";

const binary = resolveMainDbBinary();
const agent = {
  id: "a1",
  name: "Alpha",
  model: "gpt-5",
  threadId: "th1",
  updatedAt: "2026-04-01T08:00:00.000Z",
  provider: "codex",
};

describe.skipIf(!existsSync(binary))("memory, roster and usage routing rule", () => {
  const dirs: string[] = [];
  let helper: SyncRustDb;
  let calls: string[] = [];
  const spy = {
    call: <T>(method: string, params?: unknown): T => {
      calls.push(method);
      return helper.call<T>(method, params);
    },
    close: () => undefined,
  } as unknown as SyncRustDb;

  const newDir = () => {
    const dir = mkdtempSync(join(tmpdir(), "codebot-areas-route-"));
    dirs.push(dir);
    return dir;
  };

  async function open(withHelper: boolean): Promise<CodeBotDatabase> {
    const dir = newDir();
    if (withHelper) {
      helper?.close();
      helper = createSyncRustDb({
        binary,
        env: {
          CODEBOT_USER_DATA: dir,
          CODEBOT_RUST_DB_MEMORY: "1",
          CODEBOT_RUST_DB_ROSTER: "1",
          CODEBOT_RUST_DB_USAGE: "1",
        },
      });
      helper.call("db:init", { userData: dir, appVersion: "test" });
    }
    const database = new CodeBotDatabase(dir);
    await Effect.runPromise(database.initialize());
    database.replaceAgents("roster:1", [agent] as never, "agents.synced");
    return database;
  }

  afterEach(() => {
    setAgentMemoryBackendFactory(null);
    setAgentRosterBackendFactory(null);
    setAgentUsageBackend(null);
    calls = [];
  });

  afterAll(() => {
    helper?.close();
    for (const dir of dirs) rmSync(dir, { recursive: true, force: true });
  });

  describe("memory", () => {
    const work = (database: CodeBotDatabase) => {
      const memories = createAgentMemoryBackend(database);
      const made = memories.createManual("a1", "likes dark mode");
      memories.initializeSelection("a1");
      commitRemember(memories, {
        agentId: "a1",
        text: "uses staging first",
        sourceTurnId: "t1",
        inclusion: "essential",
        createdMemories: [],
      });
      return {
        texts: memories
          .list("a1")
          .map((m) => m.text)
          .sort(),
        found: memories.search("a1", "dark mode").memories?.map((m: { text: string }) => m.text),
        id: made.id.length > 0,
        selections: memories
          .listSelections("a1")
          .map((s) => s.inclusion)
          .sort(),
      };
    };

    it("(a) on, outside a transaction: Rust, same result as TS", async () => {
      const ts = await open(false);
      const rs = await open(true);
      try {
        const expected = work(ts);
        setAgentMemoryBackendFactory((limit) => new RustAgentMemoryStore(spy, limit));
        const actual = work(rs);
        expect(calls).toContain("db:memory.createManual");
        expect(calls).toContain("db:memory.commitRemember");
        expect(actual).toEqual(expected);
      } finally {
        ts.close();
        rs.close();
      }
    });

    it("(b) on, inside a TS transaction: TS path (also commitRemember), no hang, rollback works", async () => {
      const database = await open(true);
      try {
        setAgentMemoryBackendFactory((limit) => new RustAgentMemoryStore(spy, limit));
        const memories = createAgentMemoryBackend(database);
        const started = Date.now();
        const undo = new Error("undo");
        expect(() =>
          withTransaction(database.connection, () => {
            memories.createManual("a1", "inside");
            memories.initializeSelection("a1");
            commitRemember(memories, {
              agentId: "a1",
              text: "also inside",
              sourceTurnId: "t1",
              inclusion: "essential",
              createdMemories: [],
            });
            expect(memories.list("a1")).toHaveLength(2);
            throw undo;
          }),
        ).toThrow(undo);
        expect(calls).toEqual([]);
        expect(Date.now() - started).toBeLessThan(2_000);
        expect(memories.list("a1")).toEqual([]);
        expect(calls).toEqual(["db:memory.list"]);
      } finally {
        database.close();
      }
    });

    it("(c) off: all TS", async () => {
      const database = await open(true);
      try {
        work(database);
        expect(calls).toEqual([]);
      } finally {
        database.close();
      }
    });
  });

  describe("roster", () => {
    const next = { ...agent, id: "a2", name: "Beta", threadId: "th2" };
    it("(a) on, outside a transaction: Rust, same result as TS", async () => {
      const ts = await open(false);
      const rsDir = newDir();
      helper?.close();
      helper = createSyncRustDb({ binary, env: { CODEBOT_USER_DATA: rsDir, CODEBOT_RUST_DB_ROSTER: "1" } });
      helper.call("db:init", { userData: rsDir, appVersion: "test" });
      setAgentRosterBackendFactory(() => new RustAgentRoster(spy));
      const rs = new CodeBotDatabase(rsDir);
      setAgentRosterBackendFactory(null);
      await Effect.runPromise(rs.initialize());
      try {
        ts.replaceAgents("roster:2", [agent, next] as never, "agents.synced");
        rs.replaceAgents("roster:2", [agent, next] as never, "agents.synced");
        expect(calls).toContain("db:roster.replace");
        expect(rs.listAgents()).toEqual(ts.listAgents());
      } finally {
        ts.close();
        rs.close();
      }
    });

    it("(b) on, inside a TS transaction: TS path, no hang, rollback works", async () => {
      const dir = newDir();
      helper?.close();
      helper = createSyncRustDb({ binary, env: { CODEBOT_USER_DATA: dir, CODEBOT_RUST_DB_ROSTER: "1" } });
      helper.call("db:init", { userData: dir, appVersion: "test" });
      setAgentRosterBackendFactory(() => new RustAgentRoster(spy));
      const database = new CodeBotDatabase(dir);
      await Effect.runPromise(database.initialize());
      try {
        const started = Date.now();
        const undo = new Error("undo");
        expect(() =>
          withTransaction(database.connection, () => {
            database.replaceAgents("roster:in", [agent] as never, "agents.synced");
            expect(database.listAgents()).toHaveLength(1);
            throw undo;
          }),
        ).toThrow(undo);
        expect(calls).toEqual([]);
        expect(Date.now() - started).toBeLessThan(2_000);
        expect(database.listAgents()).toEqual([]);
        expect(calls).toEqual(["db:roster.list"]);
      } finally {
        database.close();
      }
    });

    it("(c) off: all TS", async () => {
      const database = await open(true);
      try {
        database.replaceAgents("roster:2", [agent, next] as never, "agents.synced");
        expect(database.listAgents()).toHaveLength(2);
        expect(calls).toEqual([]);
      } finally {
        database.close();
      }
    });
  });

  describe("usage", () => {
    const sample: UsageSample = {
      agentId: "a1",
      sessionId: "s1",
      provider: "claude",
      model: "claude-sonnet-5-5",
      turnId: "t1",
      counterId: "c1",
      tokens: { uncachedInput: 100, cachedInput: 50, cacheCreation: 0, output: 20 },
      baseline: false,
      occurredAt: "2026-05-02T10:01:00.000Z",
    };
    const rows = (database: CodeBotDatabase) =>
      database.connection
        .prepare("SELECT agent_id, turn_id, tokens_json FROM agent_usage_records ORDER BY record_id")
        .all();

    it("(a) on, outside a transaction: Rust, same result as TS", async () => {
      const ts = await open(false);
      const rs = await open(true);
      try {
        ts.usage.record(sample);
        setAgentUsageBackend(new RustAgentUsage(spy));
        rs.usage.record(sample);
        expect(calls).toContain("db:usage.record");
        expect(rows(rs)).toEqual(rows(ts));
        expect(rows(rs)).toHaveLength(1);
      } finally {
        ts.close();
        rs.close();
      }
    });

    it("(b) on, inside a TS transaction: TS path, no hang, rollback works", async () => {
      const database = await open(true);
      try {
        setAgentUsageBackend(new RustAgentUsage(spy));
        const started = Date.now();
        const undo = new Error("undo");
        expect(() =>
          withTransaction(database.connection, () => {
            database.usage.record(sample);
            expect(rows(database)).toHaveLength(1);
            throw undo;
          }),
        ).toThrow(undo);
        expect(calls).toEqual([]);
        expect(Date.now() - started).toBeLessThan(2_000);
        expect(rows(database)).toEqual([]);
      } finally {
        database.close();
      }
    });

    it("(c) off: all TS", async () => {
      const database = await open(true);
      try {
        database.usage.record(sample);
        expect(rows(database)).toHaveLength(1);
        expect(calls).toEqual([]);
      } finally {
        database.close();
      }
    });
  });
});
