// @vitest-environment node
// biome-ignore-all lint/plugin: JSON payloads cross the bridge as generic records.
// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: fixture data is plain JSON.
// Makes the fixtures of main-db area 8 MESSAGING (crates/db/tests/slices_msg/fixtures.json): the messaging store and
// the messaging history store, recorded from the TypeScript code. Every catalogue statement the stores run is recorded
// as the `db:messaging.q {op, args}` call Rust would get, with the raw result of the TS statement. The composite
// writes (`ensureLink`, `deleteForAgent`, `replaceAllowedRoles`, `savePings`, `historyTrimFiles`) are recorded with the
// exact parameters the store sends to Rust (a capture pass that writes nothing), then run on TS for the tables; the
// paged `historyRecent` with the rows of the store's own TS query. `crates/db/tests/slices_msg.rs` replays the script
// through `MainDb::call` on a fresh Rust database and requires the same results and the same table dumps.
// Run with CODEBOT_DB_WRITE_SLICE_FIXTURES=1 to write the file (Node 22+). Without it the test checks the file is current.
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { Effect } from "effect";
import { describe, expect, it, vi } from "vitest";
import { CodeBotDatabase } from "../../backend/codebot-database";
import { setMessagingRust } from "../../backend/database/messaging-route";
import { MessagingHistoryStore } from "../../backend/messaging/messaging-history-store";
import { MessagingStore } from "../../backend/messaging/messaging-store";
import type { ContextEntry } from "../../backend/messaging/messaging-types";

type Step =
  | { kind: "sql"; sql: string; params: (string | number | null)[] }
  | { kind: "call"; method: string; params: unknown; result: unknown }
  | { kind: "dump"; tables: Record<string, Record<string, unknown>[]>; where?: Record<string, string> };

interface Scenario {
  name: string;
  steps: Step[];
}

// The ids of `randomUUID` are a counter the capture pass can rewind; `record` takes the catalogue statements.
const state = vi.hoisted(() => ({ uuid: 0, record: null as null | ((step: unknown) => void) }));

vi.mock("node:crypto", async (importOriginal) => {
  const original = await importOriginal<typeof import("node:crypto")>();
  return { ...original, randomUUID: () => `uuid-${String(++state.uuid).padStart(6, "0")}` };
});

// The stores' statement helper, always on the TS connection, recording `{op, args}` and the raw TS result.
vi.mock("../../backend/database/area-statements", async (importOriginal) => {
  const original = await importOriginal<typeof import("../../backend/database/area-statements")>();
  const rows = await import("../../backend/database/database-rows");
  type Bound = string | number | null;
  return {
    ...original,
    areaStatements: (database: CodeBotDatabase, _goesToRust: unknown, method: string) => {
      const run = (mode: "all" | "get" | "run", op: string, sql: string, args: readonly Bound[], rustArgs = args) => {
        const statement = database.connection.prepare(sql);
        const raw =
          mode === "all"
            ? statement.all(...args)
            : mode === "get"
              ? statement.get(...args)
              : Number(statement.run(...args).changes);
        state.record?.({
          kind: "call",
          method,
          params: { op, args: rustArgs },
          result: JSON.parse(JSON.stringify(raw ?? null)),
        });
        return raw;
      };
      return {
        all: (op: string, sql: string, args: readonly Bound[], rustArgs?: readonly Bound[]) =>
          rows.databaseRows(run("all", op, sql, args, rustArgs)),
        get: (op: string, sql: string, args: readonly Bound[], rustArgs?: readonly Bound[]) =>
          rows.databaseRow(run("get", op, sql, args, rustArgs)),
        exec: (op: string, sql: string, args: readonly Bound[], rustArgs?: readonly Bound[]) =>
          run("run", op, sql, args, rustArgs) as number,
      };
    },
  };
});

const FIXTURES = join(import.meta.dirname, "..", "..", "..", "crates", "db", "tests", "slices_msg", "fixtures.json");
const CAPTURED = new Error("captured");
const json = <T>(value: T): T => JSON.parse(JSON.stringify(value ?? null));
const at = (clock: string) => `2026-11-02T${clock}.000Z`;

// Events and receipts without `occurred_at` (Rust stamps its own clock on non-thread events).
const EVENTS =
  "SELECT sequence, command_id, aggregate_type, aggregate_id, event_type, payload_json FROM orchestration_events ORDER BY sequence";
const RECEIPTS =
  "SELECT command_id, first_sequence, last_sequence, result_json FROM orchestration_command_receipts ORDER BY command_id";
const STORE_TABLES = {
  projection_messaging_connections: "SELECT * FROM projection_messaging_connections ORDER BY connection_id",
  projection_messaging_threads: "SELECT * FROM projection_messaging_threads ORDER BY link_id",
  projection_messaging_allowed_roles:
    "SELECT * FROM projection_messaging_allowed_roles ORDER BY connection_id, role_id",
  projection_messaging_allowed_senders:
    "SELECT * FROM projection_messaging_allowed_senders ORDER BY connection_id, sender_id",
  projection_messaging_pings:
    "SELECT * FROM projection_messaging_pings ORDER BY connection_id, platform_channel_id, thread_key, user_id",
  projection_threads: "SELECT * FROM projection_threads ORDER BY thread_id",
  projection_attachments: "SELECT * FROM projection_attachments ORDER BY attachment_id",
  orchestration_events: EVENTS,
  orchestration_command_receipts: RECEIPTS,
};
const HISTORY_TABLES = {
  projection_messaging_history:
    "SELECT * FROM projection_messaging_history ORDER BY connection_id, platform_channel_id, message_id",
};

async function open(): Promise<{ database: CodeBotDatabase; close: () => void }> {
  const dir = mkdtempSync(join(tmpdir(), "codebot-slices-msg-"));
  const database = new CodeBotDatabase(dir);
  await Effect.runPromise(database.initialize());
  return {
    database,
    close: () => {
      database.close();
      rmSync(dir, { recursive: true, force: true });
    },
  };
}

class Recorder {
  readonly steps: Step[] = [];
  constructor(readonly database: CodeBotDatabase) {
    state.record = (step) => this.steps.push(step as Step);
  }
  stop(): void {
    state.record = null;
  }
  sql(sql: string, ...params: (string | number | null)[]): void {
    this.database.connection.prepare(sql).run(...params);
    this.steps.push({ kind: "sql", sql, params });
  }
  #tables(tables: Record<string, string>): Record<string, Record<string, unknown>[]> {
    const out: Record<string, Record<string, unknown>[]> = {};
    for (const [table, query] of Object.entries(tables))
      out[table] = json(this.database.connection.prepare(query).all() as Record<string, unknown>[]);
    return out;
  }
  dump(tables: Record<string, string>): void {
    this.steps.push({ kind: "dump", tables: this.#tables(tables) });
  }
  /**
   * A write the store sends to Rust as one endpoint: first a capture pass takes the exact parameters (the Rust caller
   * throws before anything is written), then the TS path runs with the same ids and clock. `compare`: the TS result
   * is also the Rust result (a list of ids or paths); otherwise only the next dump is compared.
   */
  composite(method: string, compare: boolean, run: () => unknown): unknown {
    const before = JSON.stringify(this.#tables({ ...STORE_TABLES, ...HISTORY_TABLES }));
    const uuid = state.uuid;
    const record = state.record;
    state.record = null;
    let params: unknown;
    setMessagingRust({
      call: <T>(called: string, input?: unknown): T => {
        if (called !== method) throw new Error(`${called} called, ${method} expected`);
        params = json(input);
        throw CAPTURED;
      },
    });
    try {
      run();
      throw new Error(`${method} was not called`);
    } catch (error) {
      if (error !== CAPTURED) throw error;
    } finally {
      setMessagingRust(null);
    }
    expect(JSON.stringify(this.#tables({ ...STORE_TABLES, ...HISTORY_TABLES }))).toBe(before);
    state.uuid = uuid;
    let result: unknown;
    try {
      result = json(run());
    } finally {
      state.record = record;
    }
    this.steps.push({ kind: "call", method, params, result: compare ? result : "<ignore>" });
    return result;
  }
}

async function storeScenario(): Promise<Scenario> {
  const { database, close } = await open();
  vi.useFakeTimers({ toFake: ["Date"] });
  state.uuid = 0;
  const recorder = new Recorder(database);
  try {
    const store = new MessagingStore(database);
    const time = (clock: string) => vi.setSystemTime(new Date(at(clock)));
    time("08:00:00");
    const slack = store.ensureConnection("slack", "T001", "Work");
    time("08:00:01");
    const discord = store.ensureConnection("discord", "G001", "Guild");
    store.ensureConnection("slack", "T001", "Work again");
    store.connections();
    store.connection("messaging-missing");
    time("08:01:00");
    store.updateConnection(slack.connectionId, { enabled: true, botUserId: "B1", orchestratorAgentId: "agent-a" });
    store.updateConnection(discord.connectionId, { enabled: true, appId: "app-1", orchestratorAgentId: "agent-b" });
    store.updateConnection(discord.connectionId, { lastErrorCode: "invalid_token" });
    store.updateConnection("messaging-missing", { enabled: true });
    store.connectionForWorkspace("discord", "G001");

    time("08:02:00");
    recorder.composite("db:messaging.replaceAllowedRoles", false, () =>
      store.replaceAllowedRoles(discord.connectionId, [
        { id: "r2", name: "Mods" },
        { id: "r1", name: "Admins" },
      ]),
    );
    time("08:03:00");
    recorder.composite("db:messaging.replaceAllowedRoles", false, () =>
      store.replaceAllowedRoles(discord.connectionId, [
        { id: "r1", name: "Owners" },
        { id: "r3", name: "Helpers ✓" },
      ]),
    );
    store.allowedRoles(discord.connectionId);

    time("08:04:00");
    store.addAllowedSender(slack.connectionId, { id: "U2", kind: "contact", name: "Zed" });
    time("08:04:01");
    store.addAllowedSender(slack.connectionId, { id: "C1", kind: "group", name: "General" });
    store.addAllowedSender(slack.connectionId, { id: "U2", kind: "contact", name: "Zed Two" });
    store.setAllowedSenderReadOnly(slack.connectionId, "C1", true);
    store.setAllowedSenderReadOnly(slack.connectionId, "nobody", true);
    store.allowedSenders(slack.connectionId);
    store.removeAllowedSender(slack.connectionId, "U2");
    store.allowedSenders(slack.connectionId);
    recorder.dump(STORE_TABLES);

    time("08:05:00");
    const linkA = recorder.composite("db:messaging.ensureLink", false, () =>
      store.ensureLink({
        connectionId: slack.connectionId,
        agentId: "agent-a",
        platformChannelId: "C1",
        threadKey: "1700.1",
        isDirect: false,
        title: "General",
      }),
    ) as { linkId: string; threadId: string };
    time("08:05:01");
    const linkB = recorder.composite("db:messaging.ensureLink", false, () =>
      store.ensureLink({
        connectionId: discord.connectionId,
        agentId: "agent-b",
        platformChannelId: "D9",
        threadKey: "",
        isDirect: true,
        title: "Direct",
      }),
    ) as { linkId: string; threadId: string };
    time("08:05:02");
    recorder.composite("db:messaging.ensureLink", false, () =>
      store.ensureLink({
        connectionId: slack.connectionId,
        agentId: "agent-a",
        platformChannelId: "C2",
        threadKey: "1700.2",
        isDirect: false,
        title: "Random",
      }),
    );
    store.ensureLink({
      connectionId: slack.connectionId,
      agentId: "agent-a",
      platformChannelId: "C1",
      threadKey: "1700.1",
      isDirect: false,
      title: "General",
    });
    store.link(linkA.linkId);
    store.linkByKey(discord.connectionId, "D9", "");
    store.linkForThread(linkB.threadId);
    store.linkForThread("codebot-thread-missing");
    time("08:06:00");
    store.touch(linkA.linkId);
    time("08:06:01");
    store.touch(linkB.linkId, "cursor-1");
    store.links("agent-a");
    store.links("agent-b");
    store.threadIdsForAgent("agent-a");

    time("08:07:00");
    recorder.composite("db:messaging.savePings", false, () =>
      store.savePings({
        connectionId: slack.connectionId,
        platformChannelId: "C1",
        threadKey: "1700.1",
        userIds: ["U7"],
        agentId: "agent-a",
        text: "ping one",
      }),
    );
    time("08:07:01");
    recorder.composite("db:messaging.savePings", false, () =>
      store.savePings({
        connectionId: slack.connectionId,
        platformChannelId: "C1",
        threadKey: "1700.1",
        userIds: ["U7"],
        agentId: "agent-b",
        text: "ping two",
      }),
    );
    recorder.composite("db:messaging.savePings", false, () =>
      store.savePings({
        connectionId: discord.connectionId,
        platformChannelId: "D1",
        threadKey: "orphan",
        userIds: ["U8"],
        agentId: "agent-a",
        text: "no link",
      }),
    );
    store.pings(slack.connectionId, "C1", "1700.1");
    store.pings(slack.connectionId, "C1", "none");
    recorder.sql(
      "INSERT INTO projection_attachments (attachment_id, owner_kind, owner_id, name, path, metadata_json, created_at, last_event_sequence) VALUES (?, 'thread-message', ?, 'a.png', '/tmp/a.png', '{}', ?, 0)",
      "att-1",
      `${linkA.threadId}:msg-1`,
      at("08:07:30"),
    );
    recorder.sql(
      "INSERT INTO projection_attachments (attachment_id, owner_kind, owner_id, name, path, metadata_json, created_at, last_event_sequence) VALUES (?, 'thread-message', ?, 'b.png', '/tmp/b.png', '{}', ?, 0)",
      "att-2",
      `${linkB.threadId}:msg-1`,
      at("08:07:30"),
    );
    recorder.dump(STORE_TABLES);

    time("08:08:00");
    recorder.composite("db:messaging.deleteForAgent", true, () => store.deleteForAgent("agent-a"));
    recorder.composite("db:messaging.deleteForAgent", true, () => store.deleteForAgent("agent-none"));
    store.connections();
    store.executionThreads();
    time("08:09:00");
    store.restoreOrchestrator("agent-a", [slack.connectionId, discord.connectionId]);
    store.connections();
    recorder.dump(STORE_TABLES);
    return { name: "messaging-store", steps: recorder.steps };
  } finally {
    recorder.stop();
    vi.useRealTimers();
    close();
  }
}

const file = (id: string, size: number, path?: string) => ({
  id,
  name: `${id}.png`,
  mimeType: "image/png",
  size,
  url: `https://files.example/${id}`,
  ...(path ? { path } : {}),
});

async function historyScenario(): Promise<Scenario> {
  const { database, close } = await open();
  vi.useFakeTimers({ toFake: ["Date"] });
  state.uuid = 0;
  const recorder = new Recorder(database);
  try {
    const history = new MessagingHistoryStore(database);
    const connection = "messaging-conn-1";
    for (const [id, workspace] of [
      [connection, "T001"],
      ["messaging-conn-2", "T002"],
    ] as const)
      recorder.sql(
        "INSERT INTO projection_messaging_connections (connection_id, platform, workspace_id, workspace_name, enabled, created_at, updated_at) VALUES (?, 'slack', ?, 'Work', 1, ?, ?)",
        id,
        workspace,
        at("08:00:00"),
        at("08:00:00"),
      );
    const entry = (id: string, sentAt: string, text: string, files?: ReturnType<typeof file>[]): ContextEntry => ({
      id,
      authorName: id.startsWith("b") ? "Bot" : "Una ✓",
      text,
      sentAt: at(sentAt),
      ...(files ? { files } : {}),
    });
    history.save(connection, "C1", "t1", "U1", entry("m1", "09:00:00", "hello"), at("09:00:00"));
    history.save(
      connection,
      "C1",
      "t1",
      "U1",
      entry("m2", "09:01:00", "with files", [file("f1", 100)]),
      at("09:01:00"),
    );
    history.save(connection, "C1", "t2", "U2", entry("m3", "09:01:00", "same second"), at("09:01:00"));
    history.save(connection, "C1", "t1", "BOT", entry("b4", "09:02:00", "answer", [file("f2", 300)]), at("09:02:00"));
    history.save(connection, "C1", "t1", "U1", entry("m1", "09:03:00", "duplicate"), at("09:03:00"));
    history.save(connection, "C2", "t1", "U1", entry("m5", "09:04:00", "other place"), at("09:04:00"));
    history.save(connection, "C1", "t1", "U3", entry("m6", "08:59:00", "late arrival"), at("09:05:00"));
    for (let index = 0; index < 205; index += 1)
      history.save(
        "messaging-conn-2",
        "C9",
        "bulk",
        "U9",
        entry(`n${String(index).padStart(3, "0")}`, "10:00:00", `bulk ${index}`),
        at("10:00:00"),
      );
    history.between(connection, "C1", "t1", null, "b4");
    history.between(connection, "C1", "t1", "m1", "b4");
    history.between(connection, "C1", "t1", "m1", "missing");
    history.latest(connection, "C1", 3);
    history.saveFilePath(connection, "C1", "m2", "f1", "/files/f1.png", 120);
    history.saveFilePath(connection, "C1", "m2", "missing", "/files/x.png", 1);
    history.saveFilePath(connection, "C1", "b4", "f2", "/files/f2.png", 310);
    history.savedFile(connection, "C1", "m2", "f1");
    history.editMessage(connection, "C1", "m1", "U1", "hello, edited");
    history.editMessage(connection, "C1", "m1", "someone-else", "not mine");
    recorder.dump(HISTORY_TABLES);

    // `historyRecent`: the rows of the store's own TS query (newest first), paged like the Rust caller.
    const recent = (
      connectionId: string,
      platformChannelId: string,
      threadKey: string | null,
      before: string | null,
      limit: number,
      offsets: number[],
    ) => {
      const connectionOf = database.connection;
      const prepare = connectionOf.prepare.bind(connectionOf);
      let seen: { sql: string; values: unknown[] } | null = null;
      connectionOf.prepare = ((sql: string) => {
        const statement = prepare(sql);
        if (sql.includes("ORDER BY sent_at DESC, seq DESC")) {
          const iterate = statement.iterate.bind(statement);
          statement.iterate = ((...values: never[]) => {
            seen = { sql, values };
            return iterate(...values);
          }) as typeof statement.iterate;
        }
        return statement;
      }) as typeof connectionOf.prepare;
      try {
        history.recent(connectionId, platformChannelId, threadKey, limit, before ? { before } : {});
      } finally {
        connectionOf.prepare = prepare;
      }
      const query = seen as { sql: string; values: never[] } | null;
      if (!query) throw new Error("recent did not read the history");
      const all = json(prepare(query.sql).all(...query.values));
      for (const offset of offsets)
        recorder.steps.push({
          kind: "call",
          method: "db:messaging.historyRecent",
          params: { connectionId, platformChannelId, threadKey, before, limit: 200, offset },
          result: all.slice(offset, offset + 200),
        });
    };
    recent(connection, "C1", null, null, 10, [0]);
    recent(connection, "C1", "t1", null, 2, [0]);
    recent(connection, "C1", "t1", at("09:02:00"), 10, [0]);
    recent("messaging-conn-2", "C9", "bulk", null, 300, [0, 200]);
    recent(connection, "C3", null, null, 5, [0]);

    recorder.composite("db:messaging.historyTrimFiles", true, () => history.trimFiles(connection, 1000));
    recorder.composite("db:messaging.historyTrimFiles", true, () => history.trimFiles(connection, 200));
    recorder.composite("db:messaging.historyTrimFiles", true, () => history.trimFiles(connection, 0));
    recorder.dump(HISTORY_TABLES);
    history.saveFilePath(connection, "C1", "b4", "f2", "/files/f2-again.png", 310);
    history.forgetMessage(connection, "C1", "b4", "U1");
    history.forgetMessage(connection, "C1", "b4", "BOT");
    history.prune(at("09:01:30"));
    history.forget("messaging-conn-2");
    recorder.dump(HISTORY_TABLES);
    return { name: "messaging-history", steps: recorder.steps };
  } finally {
    recorder.stop();
    vi.useRealTimers();
    close();
  }
}

describe("main-db area 8 MESSAGING fixtures for the Rust database layer", () => {
  it("are current (or are written with CODEBOT_DB_WRITE_SLICE_FIXTURES=1)", async () => {
    const scenarios = [await storeScenario(), await historyScenario()];
    const text = `${JSON.stringify(scenarios, null, 1)}\n`;
    if (process.env.CODEBOT_DB_WRITE_SLICE_FIXTURES === "1") {
      writeFileSync(FIXTURES, text);
      return;
    }
    expect(JSON.parse(readFileSync(FIXTURES, "utf8"))).toEqual(JSON.parse(text));
  });
});
