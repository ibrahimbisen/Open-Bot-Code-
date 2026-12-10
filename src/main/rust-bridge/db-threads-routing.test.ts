// @vitest-environment node
// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: replies are plain JSON; test messages are partial.
// biome-ignore-all lint/plugin: JSON payloads cross the bridge as generic records.
// Rule "threads go to Rust only outside TS save steps" (CODEBOT_RUST_DB_THREADS): the threads methods call the Rust
// helper only when the switch is on AND the TS connection is not inside a transaction. Three cases, each on temp folders:
// (a) switch on, outside a transaction: calls reach Rust and the results and tables match a TS-only copy;
// (b) switch on, inside a TS transaction: falls back to TS, does not hang, and a rollback undoes the thread write;
// (c) switch off: nothing reaches Rust. Skipped when the helper is not built.
import { existsSync, mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import type { ConversationMessage, ConversationSnapshot } from "@codebot/contracts/ipc";
import { Effect } from "effect";
import { afterAll, afterEach, beforeAll, describe, expect, it, vi } from "vitest";
import { CodeBotDatabase } from "../../backend/codebot-database";
import { withTransaction } from "../../backend/database/sqlite-transaction";
import { setThreadsRust } from "../../backend/database/threads-route";
import { createSyncRustDb, resolveMainDbBinary, type SyncRustDb } from "./db-sync";

// Ids made with `randomUUID` are counters, so the two databases do not need equal ids to be compared.
vi.mock("node:crypto", async (importOriginal) => {
  const original = await importOriginal<typeof import("node:crypto")>();
  let counter = 0;
  return { ...original, randomUUID: () => `uuid-${String(++counter).padStart(6, "0")}` };
});

const binary = resolveMainDbBinary();
const AT = "2026-10-01T09:00:00.000Z";

function message(id: string, author: "user" | "agent", text: string): ConversationMessage {
  return { id, text, createdAt: AT, author, status: "completed" };
}

function snapshot(messages: ConversationMessage[], revision = 0): ConversationSnapshot {
  return { agentId: "ag", threadId: "th1", activeTurnId: null, revision, messages };
}

async function openDatabase(dir: string, helper: SyncRustDb | null): Promise<CodeBotDatabase> {
  // "Rust migrates first": the helper creates the schema, then TS opens the same file.
  helper?.call("db:init", { userData: dir, appVersion: "test" });
  const database = new CodeBotDatabase(dir);
  await Effect.runPromise(database.initialize());
  const agent = { id: "ag", name: "Alpha", model: "gpt-5", threadId: "th1", updatedAt: AT, provider: "codex" };
  database.replaceAgents("roster:1", [agent] as never, "agents.synced");
  return database;
}

/** Tables a thread write touches, without ids that differ between the two runs (and the wall-clock time of non-thread events, as in the slice fixtures). */
function tables(database: CodeBotDatabase): unknown {
  const all = (sql: string) => database.connection.prepare(sql).all();
  return {
    events: all(
      "SELECT sequence, aggregate_type, aggregate_id, event_type, CASE WHEN aggregate_type = 'thread' THEN occurred_at END AS occurred_at, payload_json FROM orchestration_events ORDER BY sequence",
    ),
    messages: all(
      "SELECT thread_id, message_id, turn_id, author, status, item_type, created_at, ordinal, message_json, last_event_sequence FROM projection_thread_messages ORDER BY thread_id, message_id",
    ),
  };
}

describe.skipIf(!existsSync(binary))("threads routing rule (CODEBOT_RUST_DB_THREADS)", () => {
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
    const dir = mkdtempSync(join(tmpdir(), "codebot-threads-route-"));
    dirs.push(dir);
    return dir;
  };

  beforeAll(() => {
    vi.useFakeTimers({ toFake: ["Date"] });
    vi.setSystemTime(new Date(AT));
  });

  afterEach(() => {
    setThreadsRust(null);
    calls = [];
  });

  afterAll(() => {
    vi.useRealTimers();
    helper?.close();
    for (const dir of dirs) rmSync(dir, { recursive: true, force: true });
  });

  function startHelper(dir: string): void {
    helper?.close();
    helper = createSyncRustDb({ binary, env: { CODEBOT_USER_DATA: dir, CODEBOT_RUST_DB_THREADS: "1" } });
  }

  function writes(database: CodeBotDatabase): unknown[] {
    const saved = database.persistConversation(
      snapshot([message("m1", "user", "hello"), message("m2", "agent", "hi there")]),
      "conversation.updated",
      { note: "first" },
    );
    const revision = database.appendConversationMessage({
      agentId: "ag",
      threadId: "th1",
      activeTurnId: null,
      message: message("m3", "user", "more"),
      eventType: "conversation.message-appended",
      detail: { n: 3 },
    });
    database.pinThreadMessage("th1", "m1", AT, { kind: "user" } as never);
    return [
      saved,
      revision,
      database.readConversation("ag", "th1"),
      database.threadMessageIds("th1"),
      database.pinnedThreadMessages(["th1"], 10),
      database.pinnedThreadMessageCount("th1"),
      database.threadMessagesContaining("th1", "hel", 5),
    ];
  }

  it("(a) switch on, outside a transaction: calls go to Rust and match a TS-only copy", async () => {
    const tsDir = newDir();
    const rsDir = newDir();
    const tsDatabase = await openDatabase(tsDir, null);
    startHelper(rsDir);
    const rsDatabase = await openDatabase(rsDir, helper);
    try {
      setThreadsRust(null);
      const expected = writes(tsDatabase);
      setThreadsRust(rust);
      const actual = writes(rsDatabase);
      expect(calls).toContain("db:threads.writer.persistConversation");
      expect(calls).toContain("db:threads.writer.appendMessage");
      expect(calls).toContain("db:threads.queries.read");
      expect(calls).toContain("db:threads.pin");
      expect(JSON.parse(JSON.stringify(actual))).toEqual(JSON.parse(JSON.stringify(expected)));
      expect(tables(rsDatabase)).toEqual(tables(tsDatabase));
    } finally {
      tsDatabase.close();
      rsDatabase.close();
    }
  });

  it("(a) the changed-message check on Rust gives back the caller's own message objects", async () => {
    const rsDir = newDir();
    startHelper(rsDir);
    const database = await openDatabase(rsDir, helper);
    try {
      setThreadsRust(rust);
      database.persistConversation(snapshot([message("m1", "user", "hello")]), "conversation.updated", {});
      const written = [message("m1", "user", "hello"), message("m2", "agent", "new")];
      const changed = database.changedConversationMessages("th1", written);
      expect(calls).toContain("db:threads.writer.changedMessages");
      expect(changed).toHaveLength(1);
      expect(changed[0]).toBe(written[1]);
    } finally {
      database.close();
    }
  });

  it("(a) composite saves outside a transaction call one Rust endpoint and match TS", async () => {
    const empty = {
      messageIds: new Set<string>(),
      deliveryIds: new Set<string>(),
      draftIds: new Set<string>(),
      generatedAttachmentIds: new Set<string>(),
      reactionKeys: new Set<string>(),
    };
    const mailbox = {
      messages: [],
      deliveries: [],
      drafts: [],
      generatedAttachments: [],
      pausedAgentIds: ["ag"],
      idempotency: {},
      reactions: [],
    };
    const run = (database: CodeBotDatabase) => [
      database.persistConversationAndMailbox(
        snapshot([message("m1", "user", "one")]),
        "conversation.updated",
        { a: 1 },
        mailbox,
        "mailbox.updated",
      ),
      database.persistConversationChangesAndMailbox(
        snapshot([message("m1", "user", "one")], 1),
        [message("m2", "agent", "two")],
        "conversation.updated",
        { b: 2 },
        mailbox,
        empty,
        "mailbox.updated",
      ),
      database.readMailboxState(),
    ];
    const tsDatabase = await openDatabase(newDir(), null);
    const rsDir = newDir();
    startHelper(rsDir);
    const rsDatabase = await openDatabase(rsDir, helper);
    try {
      setThreadsRust(null);
      const expected = run(tsDatabase);
      setThreadsRust(rust);
      const actual = run(rsDatabase);
      expect(calls.filter((call) => call.startsWith("db:threads.composite."))).toEqual([
        "db:threads.composite.conversationAndMailbox",
        "db:threads.composite.conversationChangesAndMailbox",
      ]);
      expect(JSON.parse(JSON.stringify(actual))).toEqual(JSON.parse(JSON.stringify(expected)));
      expect(tables(rsDatabase)).toEqual(tables(tsDatabase));
    } finally {
      tsDatabase.close();
      rsDatabase.close();
    }
  });

  it("(b) switch on, inside a TS transaction: falls back to TS, no hang, rollback undoes the write", async () => {
    const dir = newDir();
    startHelper(dir);
    const database = await openDatabase(dir, helper);
    try {
      setThreadsRust(rust);
      const started = Date.now();
      const rollback = new Error("undo");
      expect(() =>
        withTransaction(database.connection, () => {
          database.persistConversation(snapshot([message("m1", "user", "inside")]), "conversation.updated", {});
          // The uncommitted row is visible to the TS read that runs in the same transaction.
          expect(database.threadMessageIds("th1")).toEqual(["m1"]);
          throw rollback;
        }),
      ).toThrow(rollback);
      expect(calls).toEqual([]);
      expect(Date.now() - started).toBeLessThan(2_000);
      // Rolled back: no message, no event, and Rust (outside the transaction) agrees.
      expect(database.connection.prepare("SELECT count(*) AS n FROM projection_thread_messages").get()).toEqual({
        n: 0,
      });
      expect(database.threadMessageIds("th1")).toEqual([]);
      expect(calls).toEqual(["db:threads.messageIds"]);
      // A committed TS save step is also TS-only and visible to the next Rust call.
      withTransaction(database.connection, () => {
        database.persistConversation(snapshot([message("m2", "user", "kept")]), "conversation.updated", {});
      });
      expect(calls).toEqual(["db:threads.messageIds"]);
      expect(database.threadMessageIds("th1")).toEqual(["m2"]);
    } finally {
      database.close();
    }
  });

  it("(c) switch off: every call stays in TS", async () => {
    const dir = newDir();
    startHelper(dir);
    const database = await openDatabase(dir, helper);
    try {
      setThreadsRust(null);
      writes(database);
      expect(calls).toEqual([]);
      expect(database.threadMessageIds("th1")).toEqual(["m1", "m2", "m3"]);
    } finally {
      database.close();
    }
  });
});
