// @vitest-environment node
// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: replies are plain JSON.
// biome-ignore-all lint/plugin: results cross the bridge as generic JSON.
// CODEBOT_RUST_DB_MESSAGING: the messaging store and the messaging history store call the Rust helper only when the
// switch is on AND the TS connection is not inside a transaction. (a) on, outside: calls reach Rust and results and
// tables equal a TS-only copy; (b) on, inside a TS transaction: TS runs, no Rust call, no hang, rollback works;
// (c) off: nothing reaches Rust.
import { existsSync, mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { Effect } from "effect";
import { afterAll, afterEach, describe, expect, it, vi } from "vitest";
import { CodeBotDatabase } from "../../backend/codebot-database";
import { setMessagingRust } from "../../backend/database/messaging-route";
import { withTransaction } from "../../backend/database/sqlite-transaction";
import { MessagingHistoryStore } from "../../backend/messaging/messaging-history-store";
import { MessagingStore } from "../../backend/messaging/messaging-store";
import { createSyncRustDb, resolveMainDbBinary, type SyncRustDb } from "./db-sync";

vi.mock("node:crypto", async (importOriginal) => {
  const original = await importOriginal<typeof import("node:crypto")>();
  let counter = 0;
  return { ...original, randomUUID: () => `uuid-${String(++counter).padStart(6, "0")}` };
});

const binary = resolveMainDbBinary();

// Ids come from a global counter and times from the wall clock: compare by first appearance.
function normalize(value: unknown): unknown {
  const seen = new Map<string, string>();
  const text = JSON.stringify(value ?? null)
    .replace(/uuid-\d{6}/g, (id) => {
      if (!seen.has(id)) seen.set(id, `id${seen.size + 1}`);
      return seen.get(id) ?? id;
    })
    .replace(/\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d\.\d{3}Z/g, "<time>");
  return JSON.parse(text);
}

const file = (id: string, size: number, path?: string) => ({
  id,
  name: `${id}.png`,
  mimeType: "image/png",
  size,
  url: `https://files.example/${id}`,
  ...(path ? { path } : {}),
});

describe.skipIf(!existsSync(binary))("messaging routing rule (CODEBOT_RUST_DB_MESSAGING)", () => {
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
    const dir = mkdtempSync(join(tmpdir(), "codebot-messaging-route-"));
    dirs.push(dir);
    return dir;
  };

  afterEach(() => {
    setMessagingRust(null);
    calls = [];
  });

  afterAll(() => {
    helper?.close();
    for (const dir of dirs) rmSync(dir, { recursive: true, force: true });
  });

  async function open(dir: string, withHelper: boolean): Promise<CodeBotDatabase> {
    if (withHelper) {
      helper?.close();
      helper = createSyncRustDb({ binary, env: { CODEBOT_USER_DATA: dir, CODEBOT_RUST_DB_MESSAGING: "1" } });
      helper.call("db:init", { userData: dir, appVersion: "test" });
    }
    const database = new CodeBotDatabase(dir);
    await Effect.runPromise(database.initialize());
    return database;
  }

  function work(database: CodeBotDatabase): unknown[] {
    const store = new MessagingStore(database);
    const history = new MessagingHistoryStore(database);
    const slack = store.ensureConnection("slack", "ws-1", "Work");
    const again = store.ensureConnection("slack", "ws-1", "Other name");
    const discord = store.ensureConnection("discord", "guild-1", "Guild");
    store.updateConnection(slack.connectionId, { enabled: true, botUserId: "bot", orchestratorAgentId: "agent-1" });
    store.updateConnection("unknown", { enabled: true });
    store.replaceAllowedRoles(slack.connectionId, [
      { id: "r1", name: "Dev" },
      { id: "r2", name: "Ops" },
    ]);
    store.replaceAllowedRoles(slack.connectionId, [{ id: "r2", name: "Ops 2" }]);
    store.addAllowedSender(slack.connectionId, { id: "s1", kind: "contact", name: "Zoe" });
    store.addAllowedSender(slack.connectionId, { id: "s2", kind: "group", name: "Ann" });
    store.addAllowedSender(slack.connectionId, { id: "s1", kind: "contact", name: "Zoe 2" });
    const readOnly = [
      store.setAllowedSenderReadOnly(slack.connectionId, "s2", true),
      store.setAllowedSenderReadOnly(slack.connectionId, "nobody", true),
    ];
    store.removeAllowedSender(slack.connectionId, "s1");
    store.savePings({
      connectionId: slack.connectionId,
      platformChannelId: "chan-1",
      threadKey: "t1",
      userIds: ["u1", "u2"],
      agentId: "agent-1",
      text: "hello",
    });
    store.savePings({
      connectionId: slack.connectionId,
      platformChannelId: "chan-9",
      threadKey: "t1",
      userIds: ["u9"],
      agentId: "agent-1",
      text: "unlinked",
    });
    const input = (agentId: string, platformChannelId: string) => ({
      connectionId: slack.connectionId,
      agentId,
      platformChannelId,
      threadKey: "t1",
      isDirect: platformChannelId === "chan-1",
      title: `Chat ${platformChannelId}`,
    });
    const first = store.ensureLink(input("agent-1", "chan-1"));
    const same = store.ensureLink(input("agent-1", "chan-1"));
    const second = store.ensureLink(input("agent-2", "chan-2"));
    store.touch(first.linkId);
    store.touch(second.linkId, "cursor-2");

    // History: enough rows to cross the pages of the Rust read (200 rows).
    for (let index = 0; index < 450; index++) {
      const minute = String(Math.floor(index / 2)).padStart(4, "0");
      history.save(
        slack.connectionId,
        "chan-1",
        index % 3 === 0 ? "t2" : "t1",
        index % 5 === 0 ? "author-a" : "author-b",
        {
          id: `m${index}`,
          authorName: index % 5 === 0 ? "Ada" : "Ben",
          text: index % 7 === 0 ? `deploy ${index}` : `note ${index}`,
          sentAt: `2026-10-${String(1 + (Number(minute) % 28)).padStart(2, "0")}T${String(Number(minute) % 24).padStart(2, "0")}:00:00.000Z`,
          ...(index === 3 ? { files: [file("f1", 600, "/p/1"), file("f2", 100)] } : {}),
          ...(index === 4 ? { files: [file("f3", 500, "/p/3")] } : {}),
        },
        `2026-11-0${1 + (index % 2)}T00:00:00.000Z`,
      );
    }
    const saved = history.save(
      slack.connectionId,
      "chan-1",
      "t1",
      "author-a",
      { id: "m0", authorName: "x", text: "dup", sentAt: "2026-10-01T00:00:00.000Z" },
      "2026-11-01T00:00:00.000Z",
    );
    const reads = [
      history.between(slack.connectionId, "chan-1", "t1", "m1", "m100"),
      history.between(slack.connectionId, "chan-1", "t1", null, "unknown"),
      history.latest(slack.connectionId, "chan-1", 5),
      history.recent(slack.connectionId, "chan-1", null, 300),
      history.recent(slack.connectionId, "chan-1", "t1", 50),
      history.recent(slack.connectionId, "chan-1", null, 5, { query: "deploy ada" }),
      history.recent(slack.connectionId, "chan-1", "t2", 20, { before: "2026-10-05T00:00:00.000Z" }),
      history.recent(slack.connectionId, "chan-2", null, 5),
    ];
    const files = [
      history.saveFilePath(slack.connectionId, "chan-1", "m3", "f2", "/p/2", 200),
      history.saveFilePath(slack.connectionId, "chan-1", "m3", "missing", "/p/x", 1),
      history.savedFile(slack.connectionId, "chan-1", "m3", "f2"),
      history.savedFile(slack.connectionId, "chan-1", "m3", "f9"),
    ];
    history.editMessage(slack.connectionId, "chan-1", "m10", "author-a", "edited");
    history.editMessage(slack.connectionId, "chan-1", "m11", "someone-else", "ignored");
    const trimmed = [history.trimFiles(slack.connectionId, 700), history.trimFiles(slack.connectionId, 700)];
    const forgotten = [
      history.forgetMessage(slack.connectionId, "chan-1", "m3", "author-a"),
      history.forgetMessage(slack.connectionId, "chan-1", "m4", "wrong"),
    ];
    const pruned = history.prune("2026-11-02T00:00:00.000Z");
    const links = [
      store.link(first.linkId),
      store.linkByKey(slack.connectionId, "chan-2", "t1"),
      store.linkForThread(second.threadId),
      store.linkForThread("missing"),
      store.links("agent-1"),
      store.executionThreads(),
      store.threadIdsForAgent("agent-2"),
    ];
    const settings = [
      store.connections(),
      store.connection(discord.connectionId),
      store.connectionForWorkspace("slack", "ws-1"),
      store.connectionForWorkspace("slack", "none"),
      store.allowedRoles(slack.connectionId),
      store.allowedSenders(slack.connectionId),
      store.pings(slack.connectionId, "chan-1", "t1"),
    ];
    const orchestratorOf = store.deleteForAgent("agent-1");
    store.restoreOrchestrator("agent-9", orchestratorOf);
    const afterDelete = [
      store.links("agent-1"),
      store.pings(slack.connectionId, "chan-1", "t1"),
      store.pings(slack.connectionId, "chan-9", "t1"),
      store.connection(slack.connectionId),
    ];
    const forgot = history.forget(slack.connectionId);
    return [
      slack,
      again,
      readOnly,
      first,
      same,
      second,
      saved,
      reads,
      files,
      trimmed,
      forgotten,
      pruned,
      links,
      settings,
      orchestratorOf,
      afterDelete,
      forgot,
    ];
  }

  function tables(database: CodeBotDatabase): unknown {
    const read = (sql: string) => normalize(database.connection.prepare(sql).all());
    return [
      read("SELECT * FROM projection_messaging_connections ORDER BY connection_id"),
      read("SELECT * FROM projection_messaging_threads ORDER BY link_id"),
      read("SELECT * FROM projection_messaging_allowed_roles ORDER BY connection_id, role_id"),
      read("SELECT * FROM projection_messaging_allowed_senders ORDER BY connection_id, sender_id"),
      read("SELECT * FROM projection_messaging_pings ORDER BY user_id"),
      read("SELECT * FROM projection_messaging_history ORDER BY seq"),
      read("SELECT * FROM projection_threads ORDER BY thread_id"),
      read("SELECT aggregate_type, aggregate_id, event_type, payload_json FROM orchestration_events ORDER BY sequence"),
      read("SELECT result_json FROM orchestration_command_receipts ORDER BY first_sequence"),
    ];
  }

  it("(a) switch on, outside a transaction: calls go to Rust and match a TS-only copy", async () => {
    const ts = await open(newDir(), false);
    const rs = await open(newDir(), true);
    try {
      setMessagingRust(null);
      const expected = work(ts);
      setMessagingRust(rust);
      const actual = work(rs);
      for (const method of [
        "q",
        "replaceAllowedRoles",
        "savePings",
        "ensureLink",
        "deleteForAgent",
        "historyRecent",
        "historyTrimFiles",
      ])
        expect(calls).toContain(`db:messaging.${method}`);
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
      const store = new MessagingStore(database);
      setMessagingRust(rust);
      const started = Date.now();
      const rollback = new Error("undo");
      expect(() =>
        withTransaction(database.connection, () => {
          store.ensureConnection("slack", "inside", "Inside");
          expect(store.connections()).toHaveLength(1);
          throw rollback;
        }),
      ).toThrow(rollback);
      expect(calls).toEqual([]);
      expect(Date.now() - started).toBeLessThan(2_000);
      expect(store.connections()).toEqual([]);
      expect(calls).toEqual(["db:messaging.q"]);
    } finally {
      database.close();
    }
  });

  it("(c) switch off: every call stays in TS", async () => {
    const database = await open(newDir(), true);
    try {
      setMessagingRust(null);
      work(database);
      expect(calls).toEqual([]);
    } finally {
      database.close();
    }
  });
});
