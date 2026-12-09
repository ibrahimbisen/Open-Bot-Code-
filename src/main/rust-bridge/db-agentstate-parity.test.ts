// @vitest-environment node
// biome-ignore-all lint/plugin: JSON payloads cross the bridge as generic records.
// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: fixture data is plain JSON.
// Makes the fixtures of stream DB-A (crates/db/tests/slices_a/fixtures.json): agent waits, agent thread records,
// conversation runtime rows, the channel-store writes and the mailbox reads. Same script format as
// db-slices-parity.test.ts: seed SQL with fixed ids and times, then calls named like the `db:*` endpoints with the
// result the TypeScript code gave. `crates/db/tests/slices_a.rs` replays the script through `MainDb::call` on a fresh
// Rust database and requires the same results and the same table dumps.
// Run with CODEBOT_DB_WRITE_SLICE_FIXTURES=1 to write the file (Node 22+). Without it the test checks the file is current.
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { Effect } from "effect";
import { describe, expect, it, vi } from "vitest";
import { AgentThreadStore, copyBranchMessages } from "../../backend/agent-threads/agent-thread-store";
import { AgentWaitLimitError, AgentWaitStore } from "../../backend/agent-waits/agent-wait-store";
import { CodeBotDatabase } from "../../backend/codebot-database";

// Ids made with `randomUUID` are counters, so scenarios that store them are reproducible.
vi.mock("node:crypto", async (importOriginal) => {
  const original = await importOriginal<typeof import("node:crypto")>();
  let counter = 0;
  return { ...original, randomUUID: () => `uuid-${String(++counter).padStart(6, "0")}` };
});

const FIXTURES = join(import.meta.dirname, "..", "..", "..", "crates", "db", "tests", "slices_a", "fixtures.json");

type Step =
  | { kind: "sql"; sql: string; params: (string | number | null)[] }
  | { kind: "call"; method: string; params: Record<string, unknown>; result: unknown }
  | { kind: "dump"; tables: Record<string, Record<string, unknown>[]>; where?: Record<string, string> };

interface Scenario {
  name: string;
  steps: Step[];
}

const json = <T>(value: T): T => JSON.parse(JSON.stringify(value ?? null));

async function open(): Promise<{ database: CodeBotDatabase; close: () => void }> {
  const dir = mkdtempSync(join(tmpdir(), "codebot-slices-a-"));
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
  constructor(readonly database: CodeBotDatabase) {}
  sql(sql: string, ...params: (string | number | null)[]): void {
    this.database.connection.prepare(sql).run(...params);
    this.steps.push({ kind: "sql", sql, params });
  }
  call(method: string, params: Record<string, unknown>, run: () => unknown): unknown {
    let result: unknown;
    try {
      result = json(run());
    } catch (error) {
      result = {
        error: error instanceof Error ? error.message : String(error),
        code: (error as { code?: string }).code,
      };
    }
    this.steps.push({ kind: "call", method, params, result });
    return result;
  }
  /** A call whose params are only known after TS ran it (ids and command ids TS made up). */
  late(method: string, run: () => { params: Record<string, unknown>; result: unknown }): unknown {
    let outcome: { params: Record<string, unknown>; result: unknown };
    try {
      outcome = run();
      outcome = { params: outcome.params, result: json(outcome.result) };
    } catch (error) {
      throw new Error(`${method} failed in TypeScript: ${error instanceof Error ? error.message : String(error)}`);
    }
    this.steps.push({ kind: "call", method, params: outcome.params, result: outcome.result });
    return outcome.result;
  }
  /** A call whose result is not compared (the TS function returns nothing; the effect shows in the next dump). */
  callEffect(method: string, params: Record<string, unknown>, run: () => void): void {
    try {
      run();
    } catch (error) {
      this.steps.push({
        kind: "call",
        method,
        params,
        result: { error: error instanceof Error ? error.message : String(error) },
      });
      return;
    }
    this.steps.push({ kind: "call", method, params, result: "<ignore>" });
  }
  /** `tables`: table name to the full query. `where`: the same filter for the Rust side, which selects the recorded columns itself. */
  dump(tables: Record<string, string>, where: Record<string, string> = {}): void {
    const out: Record<string, Record<string, unknown>[]> = {};
    for (const [table, query] of Object.entries(tables))
      out[table] = json(this.database.connection.prepare(query).all());
    this.steps.push({ kind: "dump", tables: out, ...(Object.keys(where).length ? { where } : {}) });
  }
}

const at = (clock: string) => `2026-11-01T${clock}.000Z`;

async function waitsScenario(): Promise<Scenario> {
  const { database, close } = await open();
  try {
    const recorder = new Recorder(database);
    let counter = 0;
    let clock = "08:00:00";
    const store = new AgentWaitStore({
      database,
      createId: () => `wait-${String(++counter).padStart(3, "0")}`,
      now: () => new Date(at(clock)),
    });
    for (const id of ["routine-a", "routine-b"])
      recorder.sql(
        "INSERT INTO projection_agent_routines (routine_id, agent_id, name, instruction, active, timezone, created_at, updated_at, last_event_sequence) VALUES (?, 'agent-a', ?, 'i', 1, 'UTC', ?, ?, 0)",
        id,
        `name-${id}`,
        at("07:00:00"),
        at("07:00:00"),
      );
    const open_ = (
      agentId: string,
      request: string,
      routineId: string | null,
      time: string,
      limit?: number,
    ): unknown => {
      clock = time;
      const input = {
        agentId,
        requestMessageId: `msg-${request}`,
        requestText: `Please do ${request} — é`,
        note: `note ${request}`,
        routineId,
      };
      const waitId = `wait-${String(counter + 1).padStart(3, "0")}`;
      return recorder.call(
        "db:agentstate.waits.open",
        { waitId, ...input, now: at(time), ...(limit === undefined ? {} : { limit }) },
        () => {
          try {
            return { status: "ok", wait: store.open(input) };
          } catch (error) {
            if (error instanceof AgentWaitLimitError) return { status: "limit" };
            throw error;
          }
        },
      );
    };
    open_("agent-a", "build", null, "08:00:00");
    open_("agent-a", "deploy", "routine-a", "08:01:00");
    open_("agent-a", "review", "routine-b", "08:01:00");
    open_("agent-b", "other", null, "08:02:00");
    recorder.call("db:agentstate.waits.list", { agentId: "agent-a" }, () => store.list("agent-a"));
    recorder.call("db:agentstate.waits.list", { agentId: "nobody" }, () => store.list("nobody"));
    recorder.call("db:agentstate.waits.get", { agentId: "agent-a", waitId: "wait-002" }, () =>
      store.get("agent-a", "wait-002"),
    );
    recorder.call("db:agentstate.waits.get", { agentId: "agent-b", waitId: "wait-002" }, () =>
      store.get("agent-b", "wait-002"),
    );
    recorder.call("db:agentstate.waits.count", { agentId: "agent-a" }, () => store.count("agent-a"));
    recorder.call("db:agentstate.waits.count", { agentId: "nobody" }, () => store.count("nobody"));
    recorder.call("db:agentstate.waits.countByAgent", {}, () => [...store.countByAgent()]);
    recorder.call("db:agentstate.waits.forRoutineRun", { agentId: "agent-a", routineId: "routine-a" }, () =>
      store.forRoutineRun("agent-a", "routine-a"),
    );
    recorder.call("db:agentstate.waits.forRoutineRun", { agentId: "agent-a", routineId: "routine-z" }, () =>
      store.forRoutineRun("agent-a", "routine-z"),
    );
    clock = "09:00:00";
    recorder.callEffect(
      "db:agentstate.waits.markWoken",
      { agentId: "agent-a", waitIds: ["wait-001", "wait-002"], deliveryId: "delivery-1", now: at("09:00:00") },
      () => store.markWoken("agent-a", ["wait-001", "wait-002"], "delivery-1"),
    );
    recorder.callEffect(
      "db:agentstate.waits.markWoken",
      { agentId: "agent-a", waitIds: [], deliveryId: "delivery-2", now: at("09:00:00") },
      () => store.markWoken("agent-a", [], "delivery-2"),
    );
    // A wait id of another agent is not touched.
    recorder.callEffect(
      "db:agentstate.waits.markWoken",
      { agentId: "agent-a", waitIds: ["wait-004"], deliveryId: "delivery-3", now: at("09:00:00") },
      () => store.markWoken("agent-a", ["wait-004"], "delivery-3"),
    );
    recorder.call("db:agentstate.waits.wokenBy", { deliveryId: "delivery-1" }, () => store.wokenBy("delivery-1"));
    recorder.call("db:agentstate.waits.wokenBy", { deliveryId: "delivery-3" }, () => store.wokenBy("delivery-3"));
    recorder.call("db:agentstate.waits.delete", { agentId: "agent-a", waitId: "wait-003" }, () =>
      store.delete("agent-a", "wait-003"),
    );
    recorder.call("db:agentstate.waits.delete", { agentId: "agent-a", waitId: "wait-003" }, () =>
      store.delete("agent-a", "wait-003"),
    );
    recorder.call("db:agentstate.waits.delete", { agentId: "agent-b", waitId: "wait-001" }, () =>
      store.delete("agent-b", "wait-001"),
    );
    // The limit: INPUT_LIMITS.agentWaits (20) waits per agent, then the limit error; another agent is not blocked.
    for (let index = 0; index < 18; index++) open_("agent-a", `fill-${index}`, null, "10:00:00");
    open_("agent-a", "over", null, "10:01:00");
    open_("agent-b", "still-fine", null, "10:02:00");
    recorder.call("db:agentstate.waits.countByAgent", {}, () => [...store.countByAgent()]);
    // A deleted routine leaves the wait to any run (ON DELETE SET NULL).
    recorder.sql("DELETE FROM projection_agent_routines WHERE routine_id = 'routine-a'");
    recorder.call("db:agentstate.waits.get", { agentId: "agent-a", waitId: "wait-002" }, () =>
      store.get("agent-a", "wait-002"),
    );
    recorder.dump({
      agent_waits: "SELECT * FROM agent_waits ORDER BY wait_id",
    });
    return { name: "agent-waits", steps: recorder.steps };
  } finally {
    close();
  }
}

function agent(id: string, name: string, extra: Record<string, unknown> = {}): { id: string; [key: string]: unknown } {
  return {
    id,
    name,
    model: "gpt-5",
    threadId: `thread-${id}`,
    updatedAt: "2026-04-01T08:00:00.000Z",
    provider: "codex",
    ...extra,
  };
}

const EVENT_COLUMNS = "sequence, command_id, aggregate_type, aggregate_id, event_type, occurred_at, payload_json";
const RECEIPT_COLUMNS = "command_id, first_sequence, last_sequence, result_json";

async function agentThreadsScenario(): Promise<Scenario> {
  const { database, close } = await open();
  vi.useFakeTimers({ toFake: ["Date"] });
  try {
    const recorder = new Recorder(database);
    const clock = (time: string) => {
      vi.setSystemTime(new Date(at(time)));
      return at(time);
    };
    const store = new AgentThreadStore(database);
    const lastCommand = () =>
      (
        database.connection
          .prepare("SELECT command_id FROM orchestration_events ORDER BY sequence DESC LIMIT 1")
          .get() as {
          command_id: string;
        }
      ).command_id;
    const a1 = agent("a1", "Alpha", { provider: "claude", model: "claude-sonnet-5-5", threadId: "src1" });
    const a2 = agent("a2", "Beta", { provider: "codex", model: "gpt-5", threadId: "thread-a2" });
    clock("07:00:00");
    recorder.callEffect(
      "db:roster.replace",
      {
        commandId: "roster:1",
        agentsJson: [JSON.stringify(a1), JSON.stringify(a2)],
        eventType: "agents.synced",
        payloadJson: JSON.stringify({ agents: [a1, a2] }),
      },
      () => database.replaceAgents("roster:1", [a1, a2] as never, "agents.synced"),
    );
    // A conversation to branch from: two exchanges, a file, and a streaming reply.
    const message = (id: string, author: string, time: string, extra: Record<string, unknown> = {}) => ({
      id,
      text: `text of ${id}`,
      createdAt: at(time),
      author,
      status: "completed",
      ...extra,
    });
    const file = {
      id: "f1",
      name: "Report.txt",
      size: 3,
      kind: "file",
      mimeType: "text/plain",
      previewKind: "text",
      previewUrl: null,
    };
    const now = clock("07:30:00");
    const snapshot = {
      agentId: "a1",
      threadId: "src1",
      activeTurnId: "t3",
      revision: 0,
      messages: [
        message("u1", "user", "07:10:00", { turnId: "t1", attachments: [file] }),
        message("r1", "assistant", "07:10:05", { turnId: "t1", replyToMessageId: "u1" }),
        message("u2", "user", "07:11:00", { turnId: "t2" }),
        message("r2", "assistant", "07:11:05", { turnId: "t2", itemType: "commentary" }),
        message("r3", "assistant", "07:11:09", { turnId: "t2" }),
        message("u3", "user", "07:12:00", { turnId: "t3" }),
        message("r4", "assistant", "07:12:03", { turnId: "t3", status: "streaming" }),
      ],
    };
    const persisted = json(database.persistConversation(snapshot as never, "turn.updated", { turnId: "t3" }, "conv:1"));
    const activity = database.connection
      .prepare("SELECT activity_id FROM projection_thread_activities ORDER BY rowid DESC LIMIT 1")
      .get() as { activity_id: string } | undefined;
    recorder.steps.push({
      kind: "call",
      method: "db:threads.writer.persistConversation",
      params: {
        activityId: activity?.activity_id ?? "",
        commandId: "conv:1",
        snapshot,
        eventType: "turn.updated",
        payload: { turnId: "t3" },
        now,
      },
      result: persisted,
    });

    const created = (
      input: {
        agentId: string;
        origin: "user" | "agent";
        title: string;
        titleSource: "auto" | "agent";
        routineId?: string;
      },
      time: string,
    ) =>
      recorder.late("db:agentstate.threads.create", () => {
        const stamp = clock(time);
        const record = store.create(input);
        return {
          params: { threadId: record.threadId, ...input, routineId: input.routineId ?? null, now: stamp },
          result: record,
        };
      }) as { threadId: string; taskId: string };
    const t1 = created({ agentId: "a1", origin: "user", title: "Plan the launch", titleSource: "auto" }, "08:00:00");
    const t2 = created({ agentId: "a1", origin: "agent", title: "Ünïcode ✓ title", titleSource: "agent" }, "08:01:00");
    const t3 = created(
      { agentId: "a1", origin: "agent", title: "Nightly", titleSource: "agent", routineId: "routine-1" },
      "08:02:00",
    );
    const t4 = created({ agentId: "a2", origin: "user", title: "Other agent", titleSource: "auto" }, "08:03:00");
    const read = (method: string, params: Record<string, unknown>, run: () => unknown) =>
      recorder.call(`db:agentstate.threads.${method}`, params, run);
    const readAll = () => {
      read("task", { taskId: t1.taskId }, () => store.task(t1.taskId));
      read("task", { taskId: "nothing" }, () => store.task("nothing"));
      read("taskForThread", { threadId: t2.threadId }, () => store.taskForThread(t2.threadId));
      read("taskForThread", { threadId: "nothing" }, () => store.taskForThread("nothing"));
      read("threadForRoutine", { agentId: "a1", routineId: "routine-1" }, () =>
        store.threadForRoutine("a1", "routine-1"),
      );
      read("threadForRoutine", { agentId: "a2", routineId: "routine-1" }, () =>
        store.threadForRoutine("a2", "routine-1"),
      );
      read("list", { agentId: "a1", limit: 50 }, () => store.list("a1"));
      read("list", { agentId: "nobody", limit: 50 }, () => store.list("nobody"));
      read("recent", { agentId: "a1", after: null, limit: 2, last: null }, () => store.recent("a1", null, 2));
      read("recent", { agentId: "a1", after: at("08:01:00"), limit: 10, last: null }, () =>
        store.recent("a1", at("08:01:00"), 10),
      );
      read(
        "recent",
        { agentId: "a1", after: null, limit: 10, last: { updatedAt: at("08:02:00"), threadId: t3.threadId } },
        () => store.recent("a1", null, 10, { updatedAt: at("08:02:00"), threadId: t3.threadId }),
      );
      read("archivedPage", { agentId: "a1", last: null, limit: 5 }, () => store.archivedPage("a1", null, 5));
      read("openTaskIds", { agentId: "a1" }, () => store.openTaskIds("a1"));
      read("taskIdsForAgent", { agentId: "a1" }, () => store.taskIdsForAgent("a1"));
      read("threadIdsForAgent", { agentId: "a2" }, () => store.threadIdsForAgent("a2"));
      read("titles", { agentId: "a1" }, () => store.titles("a1"));
      read("executionThreads", {}, () => store.executionThreads());
      read("openExecutionThreads", {}, () => store.openExecutionThreads());
    };
    readAll();

    const user = (run: () => void, method: string, params: Record<string, unknown>, time: string) => {
      const stamp = clock(time);
      recorder.late(`db:agentstate.threads.${method}`, () => {
        run();
        return { params: { ...params, now: stamp }, result: "<ignore>" };
      });
    };
    const named = (method: string, user_: boolean, threadId: string, title: string, time: string) => {
      recorder.late(`db:agentstate.threads.rename`, () => {
        const stamp = clock(time);
        if (user_) store.rename(threadId, title);
        else store.retitle(threadId, title);
        return { params: { threadId, title, user: user_, commandId: lastCommand(), now: stamp }, result: "<ignore>" };
      });
      void method;
    };
    named("retitle", false, t1.threadId, "Auto title replaced", "09:00:00");
    named("rename", true, t1.threadId, "Named by the user", "09:01:00");
    named("retitle", false, t1.threadId, "Auto title must not win", "09:02:00");
    user(
      () => store.setOutcome(t2.taskId, "completed"),
      "setOutcome",
      { taskId: t2.taskId, outcome: "completed" },
      "09:03:00",
    );
    user(
      () => store.setOutcome(t4.taskId, "failed"),
      "setOutcome",
      { taskId: t4.taskId, outcome: "failed" },
      "09:03:30",
    );
    recorder.callEffect("db:agentstate.threads.setError", { taskId: t4.taskId, error: "It broke" }, () =>
      store.setError(t4.taskId, "It broke"),
    );
    recorder.callEffect("db:agentstate.threads.setError", { taskId: t4.taskId, error: null }, () =>
      store.setError(t4.taskId, null),
    );
    recorder.callEffect("db:agentstate.threads.setError", { taskId: t4.taskId, error: "Again" }, () =>
      store.setError(t4.taskId, "Again"),
    );
    user(() => store.touch(t3.taskId), "touch", { taskId: t3.taskId }, "09:04:00");
    user(() => store.close(t2.taskId), "close", { taskId: t2.taskId }, "09:05:00");
    user(() => store.close(t2.taskId), "close", { taskId: t2.taskId }, "09:05:30");
    user(() => store.park(t3.taskId), "park", { taskId: t3.taskId }, "09:06:00");
    user(() => store.park(t3.taskId), "park", { taskId: t3.taskId }, "09:06:30");
    readAll();
    user(() => store.reopen(t3.taskId), "reopen", { taskId: t3.taskId }, "09:07:00");
    read("list", { agentId: "a1", limit: 50 }, () => store.list("a1"));
    read("archivedPage", { agentId: "a1", last: null, limit: 5 }, () => store.archivedPage("a1", null, 5));

    // Branches: the source messages read, the copy, the stored branch, a repeat of the request, a refused message.
    read("branchSource", { threadId: "src1", messageId: "r3" }, () => store.branchSource("src1", "r3"));
    read("branchSource", { threadId: "src1", messageId: "r4" }, () => store.branchSource("src1", "r4"));
    read("branchSource", { threadId: "src1", messageId: "u1" }, () => store.branchSource("src1", "u1"));
    read("branchSource", { threadId: "src1", messageId: "missing" }, () => store.branchSource("src1", "missing"));
    read("branchFor", { agentId: "a1", requestId: "req-1" }, () => store.branchFor("a1", "req-1"));
    const source = store.branchSource("src1", "r3") ?? [];
    const copies = copyBranchMessages(
      source,
      new Map([["f1", { ...file, id: "f1-copy", name: "Report copy.txt" }]]) as never,
    );
    const branchInput = {
      agentId: "a1",
      requestId: "req-1",
      threadId: "codebot-thread-branch-1",
      title: "Branch of src1",
      sourceThreadId: "src1",
      sourceMessageId: "r3",
      messages: copies,
    };
    clock("10:00:00");
    recorder.call("db:agentstate.threads.branch", { ...branchInput, now: at("10:00:00") }, () =>
      store.branch(branchInput),
    );
    read("branchFor", { agentId: "a1", requestId: "req-1" }, () => store.branchFor("a1", "req-1"));
    read("branchFor", { agentId: "a2", requestId: "req-1" }, () => store.branchFor("a2", "req-1"));
    clock("10:05:00");
    recorder.call("db:agentstate.threads.branch", { ...branchInput, now: at("10:05:00") }, () =>
      store.branch(branchInput),
    );
    recorder.call(
      "db:agentstate.threads.branch",
      {
        ...branchInput,
        requestId: "req-2",
        threadId: "codebot-thread-branch-2",
        messages: [],
        now: at("10:06:00"),
      },
      () => {
        clock("10:06:00");
        return store.branch({ ...branchInput, requestId: "req-2", threadId: "codebot-thread-branch-2", messages: [] });
      },
    );
    read("task", { taskId: "codebot-thread-branch-1" }, () => store.task("codebot-thread-branch-1"));

    // Deletes: one task, a task that is not there, then everything of one agent.
    recorder.late("db:agentstate.threads.delete", () => {
      const stamp = clock("11:00:00");
      store.delete(t1.taskId);
      return { params: { taskId: t1.taskId, commandId: lastCommand(), now: stamp }, result: "<ignore>" };
    });
    recorder.callEffect(
      "db:agentstate.threads.delete",
      { taskId: "nothing", commandId: "unused", now: at("11:01:00") },
      () => store.delete("nothing"),
    );
    recorder.late("db:agentstate.threads.deleteForAgent", () => {
      const stamp = clock("11:02:00");
      store.deleteForAgent("a2");
      return { params: { agentId: "a2", commandId: lastCommand(), now: stamp }, result: "<ignore>" };
    });
    recorder.callEffect(
      "db:agentstate.threads.deleteForAgent",
      { agentId: "a2", commandId: "unused-2", now: at("11:03:00") },
      () => store.deleteForAgent("a2"),
    );
    readAll();
    recorder.dump(
      {
        projection_agent_threads: "SELECT * FROM projection_agent_threads ORDER BY thread_id",
        projection_threads: "SELECT * FROM projection_threads ORDER BY thread_id",
        projection_thread_messages:
          "SELECT thread_id, message_id, turn_id, author, status, item_type, created_at, ordinal, message_json, last_event_sequence, group_start, group_first, group_id, turn_rank FROM projection_thread_messages WHERE thread_id LIKE 'codebot-thread-branch%' ORDER BY thread_id, message_id",
        projection_attachments:
          "SELECT attachment_id, owner_kind, owner_id, name, path, metadata_json, created_at, last_event_sequence FROM projection_attachments ORDER BY attachment_id",
        orchestration_events: `SELECT ${EVENT_COLUMNS} FROM orchestration_events WHERE aggregate_type LIKE 'agent-%' OR event_type = 'thread.branched' ORDER BY sequence`,
        orchestration_command_receipts: `SELECT ${RECEIPT_COLUMNS} FROM orchestration_command_receipts WHERE command_id LIKE 'agent-thread%' ORDER BY command_id`,
      },
      {
        projection_thread_messages: "thread_id LIKE 'codebot-thread-branch%'",
        orchestration_events: "aggregate_type LIKE 'agent-%' OR event_type = 'thread.branched'",
        orchestration_command_receipts: "command_id LIKE 'agent-thread%'",
      },
    );
    return { name: "agent-threads", steps: recorder.steps };
  } finally {
    vi.useRealTimers();
    close();
  }
}

async function build(): Promise<Scenario[]> {
  return [await waitsScenario(), await agentThreadsScenario()];
}

describe("DB-A slice fixtures for the Rust database layer", () => {
  it("are current (or are written with CODEBOT_DB_WRITE_SLICE_FIXTURES=1)", async () => {
    const scenarios = await build();
    const text = `${JSON.stringify(scenarios, null, 1)}\n`;
    if (process.env.CODEBOT_DB_WRITE_SLICE_FIXTURES === "1") {
      writeFileSync(FIXTURES, text);
      return;
    }
    expect(JSON.parse(readFileSync(FIXTURES, "utf8"))).toEqual(JSON.parse(text));
  });
});
