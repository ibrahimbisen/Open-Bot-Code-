// @vitest-environment node
// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: replies are plain JSON.
// biome-ignore-all lint/plugin: results cross the bridge as generic JSON.
// CODEBOT_RUST_DB_PROJECTS: the project store and the project chat queries call the Rust helper only when the switch
// is on AND the TS connection is not inside a transaction. (a) on, outside: calls reach Rust and results and tables
// equal a TS-only copy; (b) on, inside a TS transaction: TS runs, no Rust call, no hang, rollback works; (c) off.
import { existsSync, mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import type { ProjectSummary } from "@codebot/contracts/ipc";
import { Effect } from "effect";
import { afterAll, afterEach, describe, expect, it, vi } from "vitest";
import { CodeBotDatabase } from "../../backend/codebot-database";
import { setProjectsRust } from "../../backend/database/projects-route";
import { withTransaction } from "../../backend/database/sqlite-transaction";
import { ProjectChatQueries } from "../../backend/projects/project-chat-queries";
import { ProjectStore } from "../../backend/projects/project-store";
import { createSyncRustDb, resolveMainDbBinary, type SyncRustDb } from "./db-sync";

vi.mock("node:crypto", async (importOriginal) => {
  const original = await importOriginal<typeof import("node:crypto")>();
  let counter = 0;
  return { ...original, randomUUID: () => `uuid-${String(++counter).padStart(6, "0")}` };
});

const binary = resolveMainDbBinary();

// Command ids carry a counter from the mocked `randomUUID` and updates take the wall clock: compare by first appearance.
function normalize(value: unknown): unknown {
  const seen = new Map<string, string>();
  const text = JSON.stringify(value ?? null)
    .replace(/uuid-\d{6}/g, (id) => {
      if (!seen.has(id)) seen.set(id, `id${seen.size + 1}`);
      return seen.get(id) ?? id;
    })
    // The store takes its own wall clock for updates; the fixed 2026-10 times of the seed stay.
    .replace(/20\d\d-\d\d-\d\dT\d\d:\d\d:\d\d\.\d{3}Z/g, (time) => (time.startsWith("2026-10-") ? time : "<time>"));
  return JSON.parse(text);
}

function summary(id: string, change: Partial<ProjectSummary> = {}): ProjectSummary {
  return {
    id,
    name: `Project ${id}`,
    color: null,
    mainFolder: `/work/${id}`,
    additionalFolders: [],
    accessLevel: "normal",
    defaultRuntime: null,
    replyRule: null,
    instructions: "",
    agentIds: ["agent-1", "agent-2"],
    ownerId: null,
    createdAt: "2026-10-01T08:00:00.000Z",
    updatedAt: "2026-10-01T08:00:00.000Z",
    archivedAt: null,
    ...change,
  };
}

const SEED = `
  INSERT INTO projection_threads VALUES ('t1', 'agent-1', 'One', NULL, '2026-10-01T08:00:00.000Z', '2026-10-01T08:00:00.000Z', 1);
  INSERT INTO projection_threads VALUES ('t2', 'agent-1', 'Two', NULL, '2026-10-01T08:00:00.000Z', '2026-10-01T08:00:00.000Z', 1);
  INSERT INTO projection_threads VALUES ('t3', 'agent-2', 'Three', NULL, '2026-10-01T08:00:00.000Z', '2026-10-01T08:00:00.000Z', 1);
  INSERT INTO projection_agent_threads (thread_id, agent_id, legacy_task_id, origin, title, title_source, outcome, error, created_at, updated_at, archived_at, last_event_sequence)
    VALUES ('t1', 'agent-1', 'task-1', 'user', 'Deploy plan', 'auto', 'completed', NULL, '2026-10-01T08:00:00.000Z', '2026-10-02T08:00:00.000Z', NULL, 1),
           ('t2', 'agent-1', NULL, 'user', 'Notes', 'auto', NULL, NULL, '2026-10-01T09:00:00.000Z', '2026-10-03T08:00:00.000Z', NULL, 1),
           ('t3', 'agent-2', NULL, 'agent', 'Other 100%', 'auto', NULL, NULL, '2026-10-01T09:00:00.000Z', '2026-10-04T08:00:00.000Z', NULL, 1);
  INSERT INTO projection_thread_messages (thread_id, message_id, turn_id, author, status, item_type, created_at, ordinal, message_json, last_event_sequence)
    VALUES ('t1', 'm1', NULL, 'user', 'done', NULL, '2026-10-02T08:00:00.000Z', 1, '{"text":"please Deploy the app"}', 1),
           ('t1', 'm2', NULL, 'assistant', 'done', 'commentary', '2026-10-02T08:01:00.000Z', 2, '{"text":"deploying now"}', 1),
           ('t2', 'm3', NULL, 'assistant', 'done', 'skill-event:x', '2026-10-03T08:00:00.000Z', 1, '{"text":"deploy skill"}', 1),
           ('t2', 'm4', NULL, 'assistant', 'done', NULL, '2026-10-03T08:01:00.000Z', 2, '{"text":"a  deploy note"}', 1),
           ('t3', 'm5', NULL, 'user', 'done', NULL, '2026-10-04T08:01:00.000Z', 1, '{"text":"discount 100% sure"}', 1);
`;

describe.skipIf(!existsSync(binary))("projects routing rule (CODEBOT_RUST_DB_PROJECTS)", () => {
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
    const dir = mkdtempSync(join(tmpdir(), "codebot-projects-route-"));
    dirs.push(dir);
    return dir;
  };

  afterEach(() => {
    setProjectsRust(null);
    calls = [];
  });

  afterAll(() => {
    helper?.close();
    for (const dir of dirs) rmSync(dir, { recursive: true, force: true });
  });

  async function open(dir: string, withHelper: boolean): Promise<CodeBotDatabase> {
    if (withHelper) {
      helper?.close();
      helper = createSyncRustDb({ binary, env: { CODEBOT_USER_DATA: dir, CODEBOT_RUST_DB_PROJECTS: "1" } });
      helper.call("db:init", { userData: dir, appVersion: "test" });
    }
    const database = new CodeBotDatabase(dir);
    await Effect.runPromise(database.initialize());
    database.connection.exec(SEED);
    return database;
  }

  function attempt<T>(run: () => T): T | string {
    try {
      return run();
    } catch (caught) {
      return (caught as Error).message;
    }
  }

  function work(database: CodeBotDatabase): unknown[] {
    const store = new ProjectStore({ database });
    const queries = new ProjectChatQueries({ database });
    const first = store.create(summary("p1", { color: "#aabbcc" }), "op-1");
    const replay = store.create(summary("p1", { name: "ignored" }), "op-1");
    const second = store.create(summary("p2", { createdAt: "2026-10-02T08:00:00.000Z" }));
    const errors = [
      attempt(() => store.create({ ...summary("p3"), name: "" })),
      attempt(() => store.update("missing", { name: "x" })),
    ];
    const updated = store.update("p1", { name: "Renamed", instructions: "Be brief", agentIds: ["agent-1"] });
    const archived = store.update("p2", { archivedAt: "2026-10-05T00:00:00.000Z" }, "project.archived");
    const settings = [
      store.chat("t1"),
      store.setChat("t2", { pinned: true, unseenOutcome: "failed", runtime: null }),
      store.setChat("t1", { archived: true }),
      store.setChat("t1", { archived: true }),
      store.chat("t2"),
      store.chatsWithoutThread(),
    ];
    store.setChat("ghost", { pinned: true });
    const reads = [
      store.list(),
      store.get("p1"),
      store.get("nope"),
      store.count(),
      store.createdBy("op-1"),
      store.createdBy("op-9"),
      store.chatsWithoutThread(),
    ];
    const chatQueries = [
      queries.page(["agent-1", "agent-2"], "include", undefined, 2),
      queries.page(["agent-1", "agent-2"], "exclude", undefined, 10),
      queries.page(["agent-1"], "only", undefined, 10),
      queries.page([], "include", undefined, 10),
      queries.chat("agent-1", "task-1"),
      queries.chat("agent-1", "t2"),
      queries.chat("agent-1", "none"),
      queries.chatsOfThreads(["t1", "t3", "none"]),
      [...queries.counts(["agent-1", "agent-2"])],
      queries.threadIds(["agent-2"]),
      queries.unseen(),
      queries.search(["agent-1", "agent-2"], "deploy", undefined, 10),
      queries.search(["agent-1", "agent-2"], "a deploy", undefined, 10),
      queries.search(["agent-1", "agent-2"], "100%", undefined, 10),
      queries.search(["agent-1", "agent-2"], "deploy", undefined, 1),
      queries.search(["agent-1"], "", undefined, 10),
    ];
    const nextPage = queries.page(["agent-1", "agent-2"], "include", undefined, 1);
    const following = nextPage.nextCursor
      ? queries.page(["agent-1", "agent-2"], "include", nextPage.nextCursor, 1)
      : null;
    store.forgetChats(["t1", "ghost"]);
    store.forgetChats([]);
    store.delete("p1");
    store.delete("p1");
    return [
      first,
      replay,
      second,
      errors,
      updated,
      archived,
      settings,
      reads,
      chatQueries,
      nextPage,
      following,
      store.list(),
    ];
  }

  function tables(database: CodeBotDatabase): unknown {
    const read = (sql: string) => normalize(database.connection.prepare(sql).all());
    return [
      read("SELECT * FROM cb_projects ORDER BY project_id"),
      read("SELECT * FROM cb_project_chats ORDER BY thread_id"),
      read(
        "SELECT aggregate_type, aggregate_id, event_type, payload_json, occurred_at FROM orchestration_events WHERE aggregate_type LIKE 'project%' ORDER BY sequence",
      ),
      read(
        "SELECT command_id, result_json FROM orchestration_command_receipts WHERE command_id LIKE 'project%' ORDER BY first_sequence",
      ),
    ];
  }

  it("(a) switch on, outside a transaction: calls go to Rust and match a TS-only copy", async () => {
    const ts = await open(newDir(), false);
    const rs = await open(newDir(), true);
    try {
      setProjectsRust(null);
      const expected = work(ts);
      setProjectsRust(rust);
      const actual = work(rs);
      for (const method of ["q", "create", "update", "delete", "setChat", "forgetChats", "chatSearch"])
        expect(calls).toContain(`db:projects.${method}`);
      expect(normalize(actual)).toEqual(normalize(expected));
      expect(tables(rs)).toEqual(tables(ts));
    } finally {
      ts.close();
      rs.close();
    }
  });

  it("(b) switch on, inside a TS transaction: falls back to TS, no hang, rollback undoes the write", async () => {
    const database = await open(newDir(), true);
    try {
      const store = new ProjectStore({ database });
      setProjectsRust(rust);
      const started = Date.now();
      const rollback = new Error("undo");
      expect(() =>
        withTransaction(database.connection, () => {
          store.create(summary("inside"));
          expect(store.list()).toHaveLength(1);
          throw rollback;
        }),
      ).toThrow(rollback);
      expect(calls).toEqual([]);
      expect(Date.now() - started).toBeLessThan(2_000);
      expect(store.list()).toEqual([]);
      expect(calls).toEqual(["db:projects.q"]);
    } finally {
      database.close();
    }
  });

  it("(c) switch off: every call stays in TS", async () => {
    const database = await open(newDir(), true);
    try {
      setProjectsRust(null);
      work(database);
      expect(calls).toEqual([]);
    } finally {
      database.close();
    }
  });
});
