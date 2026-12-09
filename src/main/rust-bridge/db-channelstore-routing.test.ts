// @vitest-environment node
// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: replies are plain JSON.
// biome-ignore-all lint/plugin: results cross the bridge as generic JSON.
// CODEBOT_RUST_DB_CHANNELS, the leftovers of `channel-store.ts`: the writes (commit, captureMessage, deleteMessage,
// deleteHistory, createContext, clearAgentContexts, acceptContext, saveSummary, markRead) and the remaining reads run
// on Rust only outside a TS save step. (a) on, outside: results, tables and events equal a TS-only copy; (b) on, inside
// a TS transaction: TS runs, no Rust call, no hang, rollback works; (c) off: nothing reaches Rust.
import { existsSync, mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import type { Channel, ChannelMessage, ChannelTask } from "@codebot/contracts/ipc";
import { Effect } from "effect";
import { afterAll, afterEach, beforeAll, describe, expect, it, vi } from "vitest";
import { type ChannelAssignment, ChannelStore } from "../../backend/channel-store";
import { CodeBotDatabase } from "../../backend/codebot-database";
import { setChannelsRust } from "../../backend/database/channels-route";
import { withTransaction } from "../../backend/database/sqlite-transaction";
import { createSyncRustDb, resolveMainDbBinary, type SyncRustDb } from "./db-sync";

const binary = resolveMainDbBinary();
const AT = "2026-12-01T08:00:00.000Z";

/** Ids made with `randomUUID` differ between two runs; compare their shape and first appearance. */
function normalize(value: unknown): unknown {
  const ids = new Map<string, string>();
  const text = JSON.stringify(value ?? null).replace(
    /[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}/g,
    (id) => {
      if (!ids.has(id)) ids.set(id, `id${ids.size + 1}`);
      return ids.get(id) ?? id;
    },
  );
  return JSON.parse(text);
}

describe.skipIf(!existsSync(binary))("channel-store leftovers routing rule (CODEBOT_RUST_DB_CHANNELS)", () => {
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
    const dir = mkdtempSync(join(tmpdir(), "codebot-channelstore-route-"));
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

  const message = (
    channelId: string,
    id: string,
    text: string,
    status: "completed" | "streaming" = "completed",
    extra: { author?: ChannelMessage["author"]; itemType?: string } = {},
  ): ChannelMessage =>
    ({
      id,
      channelId,
      sequence: 0,
      author: extra.author ?? { kind: "member", id: "u1", name: "Una" },
      taskId: null,
      superseded: false,
      message: {
        id,
        text,
        createdAt: AT,
        author: "user",
        status,
        ...(extra.itemType ? { itemType: extra.itemType } : {}),
      },
    }) as ChannelMessage;

  const task = (channelId: string, id: string, state: ChannelTask["state"] = "queued"): ChannelTask => ({
    id,
    channelId,
    parentTaskId: null,
    rootTaskId: id,
    ownerAgentId: "ag1",
    requestMessageId: "m1",
    instruction: `do ${id}`,
    attachmentDraftIds: [],
    expectedResult: "",
    sourceMessageIds: [],
    dependencies: [],
    resources: [],
    state,
    revision: 1,
    assignmentCount: 1,
    error: null,
  });

  const assignment = (
    channelId: string,
    id: string,
    taskId: string,
    agentId: string,
    state: ChannelAssignment["state"],
    deliveryId: string | null,
  ): ChannelAssignment => ({
    id,
    channelId,
    taskId,
    agentId,
    taskRevision: 1,
    requestMessageId: null,
    resources: [],
    deliveryId,
    turnId: null,
    state,
    throughSequence: 0,
    summaryVersion: 0,
    awaitedTaskIds: [],
    pendingRevision: null,
    pendingOutcome: null,
  });

  /** One run of every leftover: writes first, then the remaining reads. Returns what each call gave. */
  function work(database: CodeBotDatabase, folderChanges: string[][]): unknown[] {
    const store = new ChannelStore(database, (agentIds) => folderChanges.push([...agentIds]));
    const out: unknown[] = [];
    const draft = {
      name: "Operations",
      title: "Release",
      instructions: "Ship it.",
      members: [{ agentId: "ag1" }, { agentId: "ag2" }],
      leadAgentId: "ag1",
      folders: ["/work/a"],
    };
    let channel: Channel = store.create("c1", draft);
    channel = store.commit("op-create", { channel, messages: [], tasks: [], assignments: [] });
    out.push(channel);
    channel = store.update(
      channel,
      {
        messages: [
          message("c1", "m1", "hello"),
          message("c1", "m2", "working", "streaming", { author: { kind: "agent", id: "ag1", name: "One" } }),
          message("c1", "m3", "a plan", "completed", { itemType: "plan" }),
        ],
        tasks: [task("c1", "t1"), task("c1", "t2", "running")],
        assignments: [
          assignment("c1", "a1", "t1", "ag1", "queued", null),
          assignment("c1", "a2", "t2", "ag2", "running", "d2"),
        ],
      },
      "op-1",
    );
    out.push(channel);
    // Same operation id again: the stored result, nothing written.
    out.push(store.update(channel, { messages: [message("c1", "m9", "never")] }, "op-1"));
    // A streaming message completes with the same text, then one whose model content changes.
    channel = store.update(channel, { messages: [message("c1", "m2", "working", "completed")] }, "op-2");
    channel = store.update(channel, { messages: [message("c1", "m1", "hello again")] }, "op-3");
    // The same id twice in one change.
    channel = store.update(channel, { messages: [message("c1", "m4", "one"), message("c1", "m4", "two")] }, "op-4");
    // A context on an agent, accepted, then a content change below it resets the accepted position.
    out.push(store.context("c1", "ag1"));
    out.push(store.context("c1", "ag1"));
    out.push(store.context("c1", "ag2"));
    store.acceptContext("c1", "ag1", "session-1", 2, 1);
    store.acceptContext("c1", "ag1", "session-1", 2, 1);
    store.saveSummary("c1", { version: 1, throughSequence: 2, text: "so far" });
    out.push(store.summary("c1"), store.context("c1", "ag1"));
    channel = store.update(channel, { messages: [message("c1", "m1", "hello a third time")] }, "op-5");
    out.push(store.context("c1", "ag1"), store.summary("c1"));
    // The same captured message twice: the older event and its receipt are dropped.
    channel = store.captureMessage(channel, message("c1", "m5", "captured"));
    channel = store.captureMessage(channel, message("c1", "m5", "captured again"));
    out.push(channel);
    // Reads and unread counters.
    out.push(
      store.markRead("c1", "u2", 3, "r1"),
      store.markRead("c1", "u2", 99, "r2"),
      store.markRead("c1", "u2", 1, "r3"),
    );
    store.adoptReads("u2", "u3");
    store.adoptReads("u2", "u3");
    store.resetContextsForSession("session-1");
    out.push(store.context("c1", "ag1"));
    out.push(store.list("u2"), store.list("u3"));
    out.push(store.page("c1"), store.page("c1", 4, 2), store.olderExtent("c1", 3));
    out.push(
      store.assignmentsInStates("c1", ["queued", "running"]),
      store.assignmentsInStates("c1", ["completed"]),
      store.hasAssignmentInState(["running"]),
      store.hasAssignmentInState(["failed"]),
      store.hasAgentAssignmentInState("ag1", ["queued"]),
      store.hasAgentAssignmentInState("ag1", ["running"]),
      store.agentWork("ag2", ["queued", "running"]),
      store.executionThreads().length,
      store.contextThreads("c1").length,
      store.contexts("c1").map((entry) => entry.agentId),
      store.contextResetSequence("c1"),
      store.contextThreadsForAgent("ag1").length,
      store.allContextThreads().length,
      store.archivedIds().size,
      store.page("c1", 1, 1).throughSequence,
      store.memberFolders("ag1"),
      store.memberFolders("ag2"),
    );
    // Delete one message (its older events are rewritten too), then the context threads of an agent.
    const stored = store.message("c1", "m4");
    if (stored) channel = store.deleteMessage(channel, stored);
    out.push(channel, store.messages("c1"));
    store.clearAgentContexts("ag1");
    out.push(store.context("c1", "ag1"), store.contexts("c1").length);
    // Delete the history, then write after it (a deleted row stays deleted).
    out.push(store.deleteHistory(channel));
    out.push(store.messages("c1"), store.summary("c1"));
    channel = store.update(store.get("c1"), { messages: [message("c1", "m4", "back again")] }, "op-6");
    out.push(channel, store.messages("c1"), store.deleteHistory(store.create("empty", draft)));
    return out;
  }

  function tables(database: CodeBotDatabase): unknown {
    const rows = (sql: string) => database.connection.prepare(sql).all();
    return {
      channels: rows("SELECT * FROM projection_channels ORDER BY channel_id"),
      messages: rows("SELECT * FROM projection_channel_messages ORDER BY channel_id, message_id"),
      tasks: rows("SELECT * FROM projection_channel_tasks ORDER BY task_id"),
      assignments: rows("SELECT * FROM projection_channel_assignments ORDER BY assignment_id"),
      contexts: rows("SELECT * FROM projection_channel_contexts ORDER BY channel_id, agent_id"),
      summaries: rows("SELECT * FROM projection_channel_summaries ORDER BY channel_id"),
      reads: rows("SELECT * FROM projection_channel_reads ORDER BY channel_id, member_id"),
      threads: rows(
        "SELECT thread_id, agent_id, title, created_at, updated_at FROM projection_threads ORDER BY agent_id, title",
      ),
      events: rows(
        "SELECT sequence, command_id, aggregate_type, aggregate_id, event_type, occurred_at, payload_json FROM orchestration_events WHERE aggregate_type LIKE 'channel%' ORDER BY sequence",
      ),
      receipts: rows(
        "SELECT command_id, first_sequence, last_sequence, result_json FROM orchestration_command_receipts WHERE command_id LIKE 'channel%' ORDER BY first_sequence",
      ),
    };
  }

  it("(a) writes and reads go to Rust and match a TS-only copy", async () => {
    const ts = await open(newDir(), false);
    const rs = await open(newDir(), true);
    try {
      const tsFolders: string[][] = [];
      const rsFolders: string[][] = [];
      setChannelsRust(null);
      const expected = work(ts, tsFolders);
      expect(calls).toEqual([]);
      setChannelsRust(rust);
      const actual = work(rs, rsFolders);
      for (const method of [
        "q",
        "commit",
        "deleteMessage",
        "deleteHistory",
        "createContext",
        "clearAgentContexts",
        "acceptContext",
        "saveSummary",
        "markRead",
      ])
        expect(calls).toContain(`db:channels.${method}`);
      expect(normalize(actual)).toEqual(normalize(expected));
      expect(rsFolders).toEqual(tsFolders);
      expect(normalize(tables(rs))).toEqual(normalize(tables(ts)));
      // The script really wrote: a guard against comparing two empty copies.
      const kept = tables(ts) as { events: unknown[]; messages: unknown[]; contexts: unknown[]; receipts: unknown[] };
      expect(kept.events.length).toBeGreaterThan(15);
      expect(kept.messages.length).toBeGreaterThan(3);
      expect(kept.contexts.length).toBeGreaterThan(0);
      expect(kept.receipts.length).toBeGreaterThan(10);
    } finally {
      ts.close();
      rs.close();
    }
  });

  it("(b) inside a TS transaction: TS runs on the open transaction, no Rust call, rollback undoes the write", async () => {
    const database = await open(newDir(), true);
    try {
      const store = new ChannelStore(database);
      const channel = store.commit("op-create", {
        channel: store.create("c1", {
          name: "Ops",
          title: "T",
          instructions: "i",
          members: [{ agentId: "ag1" }],
          leadAgentId: "ag1",
        }),
        messages: [],
        tasks: [],
        assignments: [],
      });
      setChannelsRust(rust);
      const rollback = new Error("undo");
      expect(() =>
        withTransaction(database.connection, () => {
          store.update(channel, { messages: [message("c1", "m1", "inside")] }, "op-in");
          store.context("c1", "ag1");
          store.saveSummary("c1", { version: 1, throughSequence: 0, text: "x" });
          expect(store.messages("c1")).toHaveLength(1);
          throw rollback;
        }),
      ).toThrow(rollback);
      expect(calls).toEqual([]);
      expect(store.messages("c1")).toHaveLength(0);
      expect(store.contexts("c1")).toHaveLength(0);
      expect(store.summary("c1").version).toBe(0);
      expect(calls).toEqual(["db:channels.q", "db:channels.q", "db:channels.q"]);
    } finally {
      database.close();
    }
  });

  it("(c) switch off: every call stays in TS", async () => {
    const database = await open(newDir(), true);
    try {
      setChannelsRust(null);
      work(database, []);
      expect(calls).toEqual([]);
    } finally {
      database.close();
    }
  });
});
