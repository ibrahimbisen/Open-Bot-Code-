// @vitest-environment node
// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: replies are plain JSON.
// biome-ignore-all lint/plugin: results cross the bridge as generic JSON.
// CODEBOT_RUST_DB_CHANNELS: the channel-area stores call the Rust helper only when the switch is on AND the TS
// connection is not inside a transaction. (a) on, outside: results and rows equal a TS-only copy; (b) on, inside a TS
// transaction: TS runs, no Rust call, no hang, rollback works; (c) off: nothing reaches Rust.
import { existsSync, mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { Effect } from "effect";
import { afterAll, afterEach, beforeAll, describe, expect, it, vi } from "vitest";
import { ChannelStore } from "../../backend/channel-store";
import { CodeBotDatabase } from "../../backend/codebot-database";
import { ConversationReadStore } from "../../backend/conversation-read-store";
import { setChannelsRust } from "../../backend/database/channels-route";
import { withTransaction } from "../../backend/database/sqlite-transaction";
import { TeamChatStore } from "../../backend/team-chat-store";
import { createSyncRustDb, resolveMainDbBinary, type SyncRustDb } from "./db-sync";

const binary = resolveMainDbBinary();
const AT = "2026-12-01T08:00:00.000Z";

describe.skipIf(!existsSync(binary))("channel-area routing rule (CODEBOT_RUST_DB_CHANNELS)", () => {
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
    const dir = mkdtempSync(join(tmpdir(), "codebot-channels-route-"));
    dirs.push(dir);
    return dir;
  };

  beforeAll(() => {
    vi.useFakeTimers({ toFake: ["Date"] });
    vi.setSystemTime(new Date(AT));
  });
  afterEach(() => {
    setChannelsRust(null);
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
      helper = createSyncRustDb({ binary, env: { CODEBOT_USER_DATA: dir, CODEBOT_RUST_DB_CHANNELS: "1" } });
      helper.call("db:init", { userData: dir, appVersion: "test" });
    }
    const database = new CodeBotDatabase(dir);
    await Effect.runPromise(database.initialize());
    return database;
  }

  function seed(database: CodeBotDatabase): void {
    const db = database.connection;
    db.prepare(
      "INSERT INTO projection_threads (thread_id, agent_id, title, created_at, updated_at, last_event_sequence) VALUES ('t1', 'a1', 'T', ?, ?, 0)",
    ).run(AT, AT);
    const authors = ["user", "agent", "agent", "agent", "user", "agent"];
    for (const [index, author] of authors.entries())
      db.prepare(
        `INSERT INTO projection_thread_messages (thread_id, message_id, author, status, item_type, created_at, ordinal,
           message_json, last_event_sequence, group_start, group_first, group_id, turn_rank)
         VALUES ('t1', ?, ?, 'completed', 'message', ?, ?, '{}', 0, ?, 1, ?, 0)`,
      ).run(
        `m${index + 1}`,
        author,
        `2026-12-01T08:0${index}:00.000Z`,
        index,
        `2026-12-01T08:0${index}:00.000Z`,
        `g${index + 1}`,
      );
    db.prepare(
      "INSERT INTO projection_thread_read_baselines (thread_id, through_message_id, initialized_at) VALUES ('t1', 'm2', ?)",
    ).run(AT);
  }

  function work(database: CodeBotDatabase): unknown[] {
    seed(database);
    const store = new ConversationReadStore(database);
    const agents = [
      { id: "a1", threadId: "t1" },
      { id: "a2", threadId: null },
    ] as never;
    const out: unknown[] = [];
    out.push(store.readStateForThread("u1", "t1"));
    out.push(store.markReadForThread("u1", "t1", "m4"));
    out.push(store.markReadForThread("u1", "t1", "m1"));
    out.push(store.markReadForThread("u1", "t1", "nope"));
    out.push(store.markUnreadForThread("u1", "t1", "m3"));
    out.push(store.markUnreadForThread("u2", "t1"));
    out.push(store.listStates("u1", agents));
    store.adoptMemberState("u1", "u3");
    out.push(store.readStateForThread("u3", "t1"));
    out.push(store.markReadForThread("u1", "t1", null));
    return out;
  }

  const tables = (database: CodeBotDatabase) => ({
    reads: database.connection
      .prepare("SELECT thread_id, member_id, through_message_id FROM projection_thread_reads ORDER BY member_id")
      .all(),
    events: database.connection
      .prepare(
        "SELECT aggregate_id, event_type, payload_json FROM orchestration_events WHERE aggregate_type = 'thread-read' ORDER BY sequence",
      )
      .all(),
  });

  function chatWork(database: CodeBotDatabase): unknown[] {
    const store = new TeamChatStore(database);
    const at = (minutes: number) => new Date(Date.parse(AT) + minutes * 60_000).toISOString();
    const send = (id: string, from: string, to: string, minutes: number) =>
      store.sendMessage({
        clientMessageId: id,
        senderMemberId: from,
        recipientMemberId: to,
        text: ` ${id} ✓ `,
        createdAt: at(minutes),
      });
    const sent = [
      send("m1", "alice", "bob", 1),
      send("m2", "bob", "alice", 2),
      send("m2", "bob", "alice", 2),
      send("m3", "alice", "bob", 3),
      send("m4", "carol", "alice", 4),
    ];
    const marked = [
      store.markRead("bob", "alice", 1),
      store.markRead("bob", "alice", 99),
      store.markRead("bob", "alice", 1),
    ];
    const page = store.readConversationPage("alice", "bob", { type: "latest" }, 2);
    return [
      sent,
      marked,
      store.listThreads("alice"),
      store.readConversation("bob", "alice"),
      page,
      store.readConversationPage("alice", "bob", { type: "before", cursor: page.pageInfo.olderCursor ?? "" }, 2),
      store.readConversationPage("alice", "bob", { type: "around", messageId: "m2" } as never, 2),
      store.readConversationPage("alice", "nobody"),
    ];
  }

  const chatTables = (database: CodeBotDatabase) => ({
    threads: database.connection.prepare("SELECT * FROM projection_direct_threads ORDER BY thread_id").all(),
    messages: database.connection.prepare("SELECT * FROM projection_direct_messages ORDER BY message_id").all(),
    reads: database.connection.prepare("SELECT * FROM projection_direct_reads ORDER BY thread_id, member_id").all(),
    events: database.connection
      .prepare(
        "SELECT aggregate_id, event_type, payload_json FROM orchestration_events WHERE aggregate_type = 'direct-thread' ORDER BY sequence",
      )
      .all(),
  });

  it("(a) team chat store: statements go to Rust and match a TS-only copy", async () => {
    const ts = await open(newDir(), false);
    const rs = await open(newDir(), true);
    try {
      setChannelsRust(null);
      const expected = chatWork(ts);
      setChannelsRust(rust);
      const actual = chatWork(rs);
      for (const method of ["q", "sendDirectMessage", "markDirectRead"])
        expect(calls).toContain(`db:channels.${method}`);
      expect(actual).toEqual(expected);
      expect(chatTables(rs)).toEqual(chatTables(ts));
    } finally {
      ts.close();
      rs.close();
    }
  });

  it("(b) team chat inside a TS transaction: stays in TS and rolls back", async () => {
    const database = await open(newDir(), true);
    try {
      const store = new TeamChatStore(database);
      setChannelsRust(rust);
      const rollback = new Error("undo");
      expect(() =>
        withTransaction(database.connection, () => {
          store.sendMessage({
            clientMessageId: "m1",
            senderMemberId: "alice",
            recipientMemberId: "bob",
            text: "x",
            createdAt: AT,
          });
          expect(store.listThreads("alice")).toHaveLength(1);
          throw rollback;
        }),
      ).toThrow(rollback);
      expect(calls).toEqual([]);
      expect(store.listThreads("alice")).toEqual([]);
    } finally {
      database.close();
    }
  });

  it("(c) team chat, switch off: no Rust call", async () => {
    const database = await open(newDir(), true);
    try {
      setChannelsRust(null);
      chatWork(database);
      expect(calls).toEqual([]);
    } finally {
      database.close();
    }
  });

  function channelWork(database: CodeBotDatabase): unknown[] {
    const db = database.connection;
    db.prepare("INSERT INTO projection_channels (channel_id, channel_json) VALUES ('c1', '{}')").run();
    for (const [id, sequence, extra] of [
      ["m1", 1, {}],
      ["m2", 2, { deleted: true }],
      ["m3", 3, {}],
    ] as const)
      db.prepare(
        "INSERT INTO projection_channel_messages (channel_id, message_id, sequence, message_json) VALUES ('c1', ?, ?, ?)",
      ).run(
        id,
        sequence,
        JSON.stringify({
          id,
          channelId: "c1",
          sequence,
          author: { kind: "member", id: "u1", name: "Una" },
          taskId: null,
          superseded: false,
          message: { id, text: `hi ${id}`, createdAt: AT, author: "user", status: "completed" },
          ...extra,
        }),
      );
    const store = new ChannelStore(database);
    return [
      store.ids(),
      store.exists("c1"),
      store.exists("zz"),
      store.messages("c1"),
      store.messages("c1", 3, 1),
      store.message("c1", "m1"),
      store.message("c1", "m2"),
      store.tasks("c1"),
      store.assignments("c1"),
      store.task("c1", "none"),
      store.assignment("c1", "none"),
      store.assignmentForDelivery("none"),
      store.agentAssignments("c1", "ag1"),
    ];
  }

  it("(a) channel store reads: statements go to Rust and match a TS-only copy", async () => {
    const ts = await open(newDir(), false);
    const rs = await open(newDir(), true);
    try {
      setChannelsRust(null);
      const expected = channelWork(ts);
      setChannelsRust(rust);
      const actual = channelWork(rs);
      expect(calls).toContain("db:channels.q");
      expect(actual).toEqual(expected);
    } finally {
      ts.close();
      rs.close();
    }
  });

  it("(b) channel store reads inside a TS transaction stay in TS", async () => {
    const database = await open(newDir(), true);
    try {
      setChannelsRust(rust);
      withTransaction(database.connection, () => {
        expect(channelWork(database)[1]).toBe(true);
      });
      expect(calls).toEqual([]);
    } finally {
      database.close();
    }
  });

  it("(c) channel store, switch off: no Rust call", async () => {
    const database = await open(newDir(), true);
    try {
      setChannelsRust(null);
      channelWork(database);
      expect(calls).toEqual([]);
    } finally {
      database.close();
    }
  });

  it("(a) conversation read store: statements go to Rust and match a TS-only copy", async () => {
    const ts = await open(newDir(), false);
    const rs = await open(newDir(), true);
    try {
      setChannelsRust(null);
      const expected = work(ts);
      setChannelsRust(rust);
      const actual = work(rs);
      for (const method of ["q", "saveThreadRead"]) expect(calls).toContain(`db:channels.${method}`);
      expect(actual).toEqual(expected);
      expect(tables(rs)).toEqual(tables(ts));
    } finally {
      ts.close();
      rs.close();
    }
  });

  it("(b) inside a TS transaction: stays in TS, no hang, rollback undoes the write", async () => {
    const database = await open(newDir(), true);
    try {
      seed(database);
      const store = new ConversationReadStore(database);
      setChannelsRust(rust);
      const rollback = new Error("undo");
      expect(() =>
        withTransaction(database.connection, () => {
          store.markReadForThread("u1", "t1", "m4");
          expect(tables(database).reads).toHaveLength(1);
          throw rollback;
        }),
      ).toThrow(rollback);
      expect(calls).toEqual([]);
      expect(tables(database).reads).toEqual([]);
    } finally {
      database.close();
    }
  });

  it("(c) switch off: no Rust call", async () => {
    const database = await open(newDir(), true);
    try {
      setChannelsRust(null);
      work(database);
      expect(calls).toEqual([]);
    } finally {
      database.close();
    }
  });
});
