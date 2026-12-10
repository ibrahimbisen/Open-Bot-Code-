// @vitest-environment node
// biome-ignore-all lint/plugin: JSON payloads cross the bridge as generic records.
// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: fixture data is plain JSON; the dependency doubles are partial.
// Makes the fixtures of the Tauri app's `routineResults` channels (crates/workflow-app/tests/routine_results/fixtures.json).
// The real handlers (`routineResultIpcHandlers` through `registerIpcGroup`, so errors carry Electron's reference) run
// over the real `createRoutineResults` and `RoutineResultStore` (real database) and the real `MessagingStore`. The
// other parts are doubles whose rules `tests/routine_results_parity.rs` copies: the mailbox (`runTurns`), the turn
// answers, and the running messaging (`destinationOptions` / `deliver` of messaging-threads.ts over an outbound double
// with scripted answers), and the remote servers (`supportsCapability`, and `request` with the decoder applied as
// `decodeOrProtocolError` of remote-server-client.ts applies it, over scripted answers; a refused answer fails as
// `RemoteServerManager.request` fails: `RemoteWorkflowError` around the `RemoteProtocolError`). Each step records the answer
// or the error, the `changed` agents, the posts, the remote requests, and the tables.
// Timers never fire here (each wait is a minute or more): the steps start the sweeps that a timer would start.
// Run with CODEBOT_WRITE_ROUTINE_RESULTS_FIXTURES=1 to write the file (Node 24). Without it the test checks it is current.
import { mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { sourceText } from "@codebot/i18n/source";
import { Effect } from "effect";
import { describe, expect, it, vi } from "vitest";
import { CodeBotDatabase } from "../../backend/codebot-database";
import { MessagingStore } from "../../backend/messaging/messaging-store";
import { RoutineResultStore } from "../../backend/routine-results/routine-result-store";
import { createRoutineResults, type RoutineResultsHandle } from "../../backend/routine-results/routine-results";
import { registerIpcGroup } from "../ipc/define-ipc-group";
import { routineResultIpcHandlers } from "../ipc/routine-result-handlers";
import { RemoteProtocolError } from "../remote-server-errors";
import { RemoteWorkflowError } from "../remote-service-effects";

const { registrations } = vi.hoisted(() => ({
  registrations: new Map<string, (event: unknown, payload?: unknown) => unknown>(),
}));

vi.mock("electron", () => ({
  ipcMain: {
    handle(channel: string, listener: (event: unknown, payload?: unknown) => unknown) {
      registrations.set(channel, listener);
    },
  },
}));

const FIXTURES = join(
  import.meta.dirname,
  "..",
  "..",
  "..",
  "crates",
  "workflow-app",
  "tests",
  "routine_results",
  "fixtures.json",
);
const TRUSTED = { senderFrame: { url: "codebot-app://app/index.html" }, sender: { id: 1 } };
const MESSAGING_NAME_LIMIT = 256;
const WAIT_MS = 40;

// biome-ignore lint/suspicious/noExplicitAny: recorder
type Json = any;
type Sql = string | number | null;

/** The outbound double: the places of each connection (`"fail"`: the call fails) and the answers of the posts. */
interface Outbound {
  places: Record<string, { id: string; name: string }[] | "fail">;
  answers: string[];
}

/** The remote servers double: the capabilities of each server and the answers of the requests, in order. */
interface Remote {
  capabilities: Record<string, string[]>;
  answers: Json[];
}

class Recorder {
  readonly steps: Json[] = [];
  readonly turns = new Map<string, { turnIds: string[]; waiting: boolean } | null>();
  readonly answers = new Map<string, string | null>();
  readonly changed: string[][] = [];
  readonly posts: Json[] = [];
  readonly requests: Json[] = [];
  outbound: Outbound | null = null;
  remote: Remote = { capabilities: {}, answers: [] };
  readonly database: CodeBotDatabase;
  readonly messaging: MessagingStore;
  service!: RoutineResultsHandle;

  constructor(database: CodeBotDatabase) {
    this.database = database;
    this.messaging = new MessagingStore(database);
  }

  async start(): Promise<void> {
    this.service = await Effect.runPromise(
      createRoutineResults({
        store: new RoutineResultStore(this.database),
        runTurns: (deliveryId) => this.turns.get(deliveryId) ?? null,
        turnAnswer: (agentId, turnId) => this.answers.get(`${agentId}:${turnId}`) ?? null,
        connection: (connectionId) => {
          const record = this.messaging.connection(connectionId);
          return record?.enabled ? { platform: record.platform, name: record.workspaceName } : null;
        },
        options: () => this.destinationOptions(),
        post: (connectionId, placeId, markdown) => this.deliver(connectionId, placeId, markdown),
        changed: (agentIds) => {
          this.changed.push([...agentIds]);
        },
      }),
    );
    registrations.clear();
    registerIpcGroup(
      "routineResults",
      routineResultIpcHandlers({
        routineResults: this.service,
        remoteServers: {
          supportsCapability: (serverId: string, capability: string) =>
            this.remote.capabilities[serverId]?.includes(capability) ?? false,
          request: (serverId: string, path: string, decoder: (value: unknown) => unknown, init?: Json) =>
            Effect.suspend(() => {
              this.requests.push({ serverId, path, method: init?.method ?? null, body: init?.body ?? null });
              const answer = this.remote.answers.shift();
              try {
                return Effect.succeed(decoder(answer));
              } catch (error) {
                const refused = new RemoteProtocolError("protocol_error", sourceText("error.remote.unsafeData"), null, {
                  cause: error,
                });
                return Effect.fail(new RemoteWorkflowError({ cause: refused }));
              }
            }),
        } as never,
      }).routineResults,
    );
  }

  /** `MessagingThreads.destinationOptions` over the outbound double. */
  destinationOptions(): Effect.Effect<Json[]> {
    return Effect.sync(() =>
      this.messaging
        .connections()
        .filter((record) => record.enabled)
        .map((record) => {
          const places = this.outbound?.places[record.connectionId];
          const answer: { places: Exclude<typeof places, undefined | "fail"> } | { error: string } =
            this.outbound && places !== undefined && places !== "fail" ? { places } : { error: "x" };
          return {
            connectionId: record.connectionId,
            platform: record.platform,
            connectionName: record.workspaceName.slice(0, MESSAGING_NAME_LIMIT),
            places:
              "places" in answer
                ? answer.places.map((place) => ({ id: place.id, name: place.name.slice(0, MESSAGING_NAME_LIMIT) }))
                : [],
            placesFailed: "error" in answer,
          };
        }),
    );
  }

  /** `MessagingThreads.deliver` over the outbound double. */
  deliver(connectionId: string, placeId: string, markdown: string): Effect.Effect<Json> {
    return Effect.suspend((): Effect.Effect<Json> => {
      if (!this.messaging.connection(connectionId)?.enabled) return Effect.succeed({ failure: "gone" });
      const outbound = this.outbound;
      if (!outbound) return Effect.succeed({ failure: "not-running" });
      this.posts.push({ connectionId, placeId, markdown });
      const answer = outbound.answers.shift() ?? "posted";
      if (answer === "die") return Effect.die(new Error("The messaging service stopped."));
      return Effect.succeed(answer === "posted" ? { posted: true } : { failure: answer });
    });
  }

  clock(now: string): void {
    vi.setSystemTime(new Date(now));
    this.steps.push({ kind: "clock", now });
  }

  sql(sql: string, ...params: Sql[]): void {
    this.database.connection.prepare(sql).run(...params);
    this.steps.push({ kind: "sql", sql, params });
  }

  setTurns(deliveryId: string, value: { turnIds: string[]; waiting: boolean } | null): void {
    this.turns.set(deliveryId, value);
    this.steps.push({ kind: "turns", deliveryId, value });
  }

  setAnswer(agentId: string, turnId: string, text: string | null): void {
    this.answers.set(`${agentId}:${turnId}`, text);
    this.steps.push({ kind: "answer", agentId, turnId, text });
  }

  setRemote(remote: Remote): void {
    this.remote = { capabilities: remote.capabilities, answers: [...remote.answers] };
    this.steps.push({ kind: "remote", remote });
  }

  setOutbound(outbound: Outbound | null): void {
    this.outbound = outbound ? { places: outbound.places, answers: [...outbound.answers] } : null;
    this.steps.push({ kind: "outbound", outbound });
  }

  async settle(): Promise<void> {
    await new Promise((resolve) => setTimeout(resolve, WAIT_MS));
  }

  effects(): Json {
    return { changed: this.changed.splice(0), posts: this.posts.splice(0), requests: this.requests.splice(0) };
  }

  async call(channel: string, payload: Json): Promise<void> {
    const listener = registrations.get(channel);
    if (!listener) throw new Error(`No handler for ${channel}.`);
    try {
      const result = await listener(TRUSTED, payload);
      await this.settle();
      this.steps.push({ kind: "call", channel, payload, result: result ?? null, ...this.effects() });
    } catch (error) {
      if (!(error instanceof Error)) throw new Error(`${channel} threw ${String(error)}`, { cause: error });
      const reference = /^Error\[ref:(.+)\]$/u.exec(error.name)?.[1] ?? null;
      await this.settle();
      this.steps.push({
        kind: "call",
        channel,
        payload,
        error: { message: error.message, reference },
        ...this.effects(),
      });
    }
  }

  async sweep(): Promise<void> {
    await Effect.runPromise(this.service.sweep());
    await this.settle();
    this.steps.push({ kind: "sweep", ...this.effects() });
  }

  async notice(event: Json): Promise<void> {
    await Effect.runPromise(this.service.notice(event));
    await this.settle();
    this.steps.push({ kind: "notice", event, ...this.effects() });
  }

  async recover(): Promise<void> {
    await Effect.runPromise(this.service.recover());
    await this.settle();
    this.steps.push({ kind: "recover", ...this.effects() });
  }

  async restart(): Promise<void> {
    await Effect.runPromise(this.service.close());
    await this.start();
    this.steps.push({ kind: "restart" });
  }

  dump(): void {
    const tables = {
      routine_result_destinations: this.database.connection
        .prepare("SELECT * FROM routine_result_destinations ORDER BY routine_id")
        .all(),
      routine_result_deliveries: this.database.connection
        .prepare("SELECT * FROM routine_result_deliveries ORDER BY run_id")
        .all(),
    };
    this.steps.push({ kind: "dump", tables: JSON.parse(JSON.stringify(tables)) });
  }
}

const local = (payload?: Json) => ({ serverId: "local", ...(payload === undefined ? {} : { payload }) });

function routine(r: Recorder, routineId: string, agentId: string, name: string): void {
  r.sql(
    `INSERT INTO projection_agent_routines (routine_id, agent_id, name, instruction, active, timezone, created_at, updated_at, last_event_sequence)
     VALUES (?, ?, ?, 'Do it.', 1, 'UTC', '2026-06-01T00:00:00.000Z', '2026-06-01T00:00:00.000Z', 0)`,
    routineId,
    agentId,
    name,
  );
}

function connection(r: Recorder, id: string, platform: string, name: string, enabled: number, createdAt: string): void {
  r.sql(
    `INSERT INTO projection_messaging_connections (connection_id, platform, workspace_id, workspace_name, enabled, created_at, updated_at)
     VALUES (?, ?, ?, ?, ?, ?, ?)`,
    id,
    platform,
    `ws-${id}`,
    name,
    enabled,
    createdAt,
    createdAt,
  );
}

function run(
  r: Recorder,
  runId: string,
  routineId: string,
  agentId: string,
  status: string,
  updatedAt: string,
  deliveryId: string | null,
): void {
  r.sql(
    `INSERT INTO projection_routine_runs (run_id, routine_id, agent_id, trigger_id, run_kind, scheduled_for, routine_name, instruction, delivery_id, status, error, created_at, updated_at, last_event_sequence)
     VALUES (?, ?, ?, NULL, 'manual', ?, (SELECT name FROM projection_agent_routines WHERE routine_id = ?), 'Do it.', ?, ?, NULL, ?, ?, 0)`,
    runId,
    routineId,
    agentId,
    updatedAt,
    routineId,
    deliveryId,
    status,
    updatedAt,
    updatedAt,
  );
}

function delivery(r: Recorder, deliveryId: string, agentId: string, status: string): void {
  r.sql(
    `INSERT OR IGNORE INTO projection_mailbox_messages (message_id, sender_kind, sender_agent_id, text, reply_to_message_id, created_at, message_json, last_event_sequence)
     VALUES (?, 'user', NULL, 'Run the routine.', NULL, '2026-06-01T00:00:00.000Z', '{}', 0)`,
    `message-${deliveryId}`,
  );
  r.sql(
    `INSERT INTO projection_deliveries (delivery_id, message_id, recipient_agent_id, status, turn_id, error, created_at, delivery_json, last_event_sequence)
     VALUES (?, ?, ?, ?, NULL, NULL, '2026-06-01T00:00:00.000Z', '{}', 0)`,
    deliveryId,
    `message-${deliveryId}`,
    agentId,
    status,
  );
}

async function scenario(r: Recorder): Promise<void> {
  r.clock("2026-06-01T10:00:00.000Z");
  routine(r, "r1", "a1", "Morning report");
  routine(r, "r2", "a1", "Evening; report");
  routine(r, "r3", "a2", "Weekly");
  connection(r, "c-slack", "slack", `Acmes ${"🙂".repeat(140)}`, 1, "2026-05-01T00:00:00.000Z");
  connection(r, "c-discord", "discord", "Guild", 1, "2026-05-02T00:00:00.000Z");
  connection(r, "c-off", "telegram", "Off bot", 0, "2026-05-03T00:00:00.000Z");
  connection(r, "c-matrix", "matrix", "Other platform", 1, "2026-05-04T00:00:00.000Z");

  // Inputs and the scope of each channel.
  await r.call("routine-results:options", local());
  await r.call("routine-results:options", {});
  await r.call("routine-results:options", []);
  await r.call("routine-results:options", { serverId: " " });
  await r.call("routine-results:options", { serverId: "x".repeat(129) });
  await r.call("routine-results:destination", local({ agentId: "a1" }));
  await r.call("routine-results:destination", local({ agentId: "a1", routineId: "" }));
  await r.call("routine-results:destination", local({ agentId: "a1", routineId: "r".repeat(129) }));
  await r.call("routine-results:destination", local({ agentId: "a2", routineId: "r1" }));
  await r.call("routine-results:destination", local({ agentId: "a1", routineId: "r-missing" }));
  await r.call("routine-results:destination", local({ agentId: "a1", routineId: "r1" }));
  await r.call("routine-results:set-destination", local({ agentId: "a1", routineId: "r1" }));
  await r.call(
    "routine-results:set-destination",
    local({ agentId: "a1", routineId: "r1", destination: { connectionId: "c-slack", placeId: "p1" } }),
  );
  await r.call(
    "routine-results:set-destination",
    local({
      agentId: "a1",
      routineId: "r1",
      destination: { connectionId: "c-slack", placeId: "p1", placeName: "n".repeat(257) },
    }),
  );
  await r.call(
    "routine-results:set-destination",
    local({ agentId: "a1", routineId: "r1", destination: { connectionId: "c-off", placeId: "p1", placeName: "x" } }),
  );
  await r.call(
    "routine-results:set-destination",
    local({ agentId: "a1", routineId: "r1", destination: { connectionId: "c-gone", placeId: "p1", placeName: "x" } }),
  );
  await r.call(
    "routine-results:set-destination",
    local({ agentId: "a2", routineId: "r1", destination: { connectionId: "c-slack", placeId: "p1", placeName: "x" } }),
  );
  await r.call("routine-results:deliveries", { agentId: "a1" });
  await r.call("routine-results:deliveries", { agentId: "a2", routineId: "r1" });
  await r.call("routine-results:deliveries", { serverId: "local", payload: { agentId: "a1", routineId: "r1" } });
  await r.call("routine-results:deliveries", { agentId: "a1", routineId: "r1" });
  await r.call("routine-results:resend", { agentId: "a1" });
  await r.call("routine-results:resend", { agentId: "a1", runId: "run-missing" });

  // Other servers: the capability, the route and body, and the decoder of the answer.
  r.setRemote({
    capabilities: { "srv-new": ["routine-results-v1"], "srv-old": ["projects-v1"] },
    answers: [
      {
        connections: [
          {
            connectionId: "c1",
            platform: "slack",
            connectionName: "Acme",
            places: [{ id: "P1", name: "#a" }],
            placesFailed: false,
            more: 1,
          },
        ],
        extra: true,
      },
      {
        connections: [{ connectionId: "c1", platform: "matrix", connectionName: "M", places: [], placesFailed: false }],
      },
      { connections: "none" },
      { destination: null },
      {
        destination: { connectionId: "c1", platform: "discord", connectionName: "G", placeId: "D1", placeName: "news" },
      },
      {},
      [],
      { destination: { connectionId: "c1", platform: "slack", connectionName: "G", placeId: "", placeName: "x" } },
    ],
  });
  await r.call("routine-results:options", { serverId: "srv-old" });
  await r.call("routine-results:options", { serverId: "Local" });
  await r.call("routine-results:options", { serverId: "srv-new", payload: { ignored: true } });
  await r.call("routine-results:options", { serverId: "srv-new" });
  await r.call("routine-results:options", { serverId: "srv-new" });
  await r.call("routine-results:destination", { serverId: "srv-new", payload: { agentId: "a1" } });
  await r.call("routine-results:destination", { serverId: "srv-old", payload: { agentId: "a1", routineId: "r1" } });
  await r.call("routine-results:destination", {
    serverId: "srv-new",
    payload: { agentId: "a1", routineId: "r-remote", extra: 1 },
  });
  await r.call("routine-results:set-destination", {
    serverId: "srv-new",
    payload: {
      agentId: "a1",
      routineId: "r-remote",
      destination: { connectionId: "c1", placeId: "D1", placeName: "news", x: 1 },
    },
  });
  await r.call("routine-results:destination", { serverId: "srv-new", payload: { agentId: "a1", routineId: "r1" } });
  await r.call("routine-results:set-destination", {
    serverId: "srv-new",
    payload: { agentId: "a1", routineId: "r1", destination: null },
  });
  await r.call("routine-results:destination", { serverId: "srv-new", payload: { agentId: "a1", routineId: "r1" } });
  await r.call("routine-results:deliveries", { serverId: "srv-new", payload: { agentId: "a1", routineId: "r1" } });

  // Destinations.
  r.clock("2026-06-01T10:01:00.000Z");
  await r.call(
    "routine-results:set-destination",
    local({
      agentId: "a1",
      routineId: "r1",
      destination: { connectionId: "c-slack", placeId: "C01", placeName: "#general", extra: true },
      more: 1,
    }),
  );
  await r.call(
    "routine-results:set-destination",
    local({
      agentId: "a1",
      routineId: "r2",
      destination: { connectionId: "c-discord", placeId: "D01", placeName: "news" },
    }),
  );
  await r.call(
    "routine-results:set-destination",
    local({
      agentId: "a2",
      routineId: "r3",
      destination: { connectionId: "c-slack", placeId: "C02", placeName: "#weekly" },
    }),
  );
  await r.call("routine-results:destination", local({ agentId: "a1", routineId: "r1" }));
  r.setOutbound({
    places: {
      "c-slack": [
        { id: "C01", name: "#general" },
        { id: "C02", name: `#${"w".repeat(300)}` },
      ],
      "c-discord": "fail",
    },
    answers: [],
  });
  await r.call("routine-results:options", local());
  r.setOutbound(null);
  r.dump();

  // Runs: answers, quiet answers, waits for teammates, failed runs.
  r.clock("2026-06-01T11:00:00.000Z");
  run(r, "run-1", "r1", "a1", "succeeded", "2026-06-01T10:30:00.000Z", "d-1");
  r.setTurns("d-1", { turnIds: ["t-1a", "t-1b"], waiting: false });
  r.setAnswer("a1", "t-1a", "");
  r.setAnswer("a1", "t-1b", "The report is ready.");
  run(r, "run-2", "r2", "a1", "succeeded", "2026-06-01T10:31:00.000Z", "d-2");
  r.setTurns("d-2", { turnIds: ["t-2"], waiting: false });
  r.setAnswer("a1", "t-2", "  [[no-update]] ");
  run(r, "run-3", "r3", "a2", "succeeded", "2026-06-01T10:32:00.000Z", "d-3");
  r.setTurns("d-3", { turnIds: ["t-3"], waiting: true });
  run(r, "run-4", "r1", "a1", "failed", "2026-06-01T10:33:00.000Z", "d-4");
  delivery(r, "d-4", "a1", "completed");
  r.setTurns("d-4", { turnIds: ["t-4"], waiting: false });
  r.setAnswer("a1", "t-4", "[SILENT]");
  run(r, "run-5", "r1", "a1", "failed", "2026-06-01T10:34:00.000Z", "d-5");
  delivery(r, "d-5", "a1", "failed");
  run(r, "run-6", "r1", "a1", "running", "2026-06-01T10:35:00.000Z", null);
  run(r, "run-7", "r1", "a1", "succeeded", "2026-05-20T10:00:00.000Z", null);
  run(r, "run-8", "r1", "a1", "succeeded", "2026-06-01T10:36:00.000Z", null);
  await r.sweep();
  r.dump();
  await r.call("routine-results:deliveries", { agentId: "a1", routineId: "r1" });
  await r.call("routine-results:deliveries", { agentId: "a1", routineId: "r2" });

  // Sending: messaging is off, then a retry, a refusal, and a post.
  r.clock("2026-06-01T11:02:00.000Z");
  await r.sweep();
  r.dump();
  r.setOutbound({ places: {}, answers: ["not-running", "refused"] });
  r.clock("2026-06-01T11:04:00.000Z");
  await r.sweep();
  r.dump();
  r.clock("2026-06-01T11:10:00.000Z");
  await r.sweep();
  r.dump();
  await r.call("routine-results:resend", { agentId: "a2", runId: "run-1" });
  await r.call("routine-results:resend", { agentId: "a1", runId: "run-1" });
  r.dump();
  await r.call("routine-results:deliveries", { agentId: "a1", routineId: "r1" });

  // The teammate answers; the wait ends.
  r.clock("2026-06-01T12:00:00.000Z");
  r.setTurns("d-3", { turnIds: ["t-3"], waiting: false });
  r.setAnswer("a2", "t-3", "Weekly numbers.");
  r.setOutbound({ places: {}, answers: ["unknown"] });
  await r.notice({ type: "thread-turn-completed", agentId: "a2" });
  await r.notice({ type: "turn-completed", agentId: "a2", turnId: "t-3" });
  r.dump();

  // A connection that is gone, a lost post, an expired delivery.
  r.clock("2026-06-01T12:10:00.000Z");
  run(r, "run-9", "r2", "a1", "succeeded", "2026-06-01T12:05:00.000Z", "d-9");
  r.setTurns("d-9", { turnIds: ["t-9"], waiting: false });
  r.setAnswer("a1", "t-9", "Evening numbers.");
  r.sql("UPDATE projection_messaging_connections SET enabled = 0 WHERE connection_id = ?", "c-discord");
  await r.notice({ type: "queue-changed", agentId: "a1" });
  r.dump();
  r.sql("UPDATE projection_messaging_connections SET enabled = 1 WHERE connection_id = ?", "c-discord");
  run(r, "run-10", "r2", "a1", "succeeded", "2026-06-01T12:11:00.000Z", "d-10");
  r.setTurns("d-10", { turnIds: ["t-10"], waiting: false });
  r.setAnswer("a1", "t-10", "Late numbers.");
  r.setOutbound({ places: {}, answers: ["die", "posted"] });
  r.clock("2026-06-01T12:12:00.000Z");
  await r.notice({ type: "routines-changed", agentId: "a1" });
  r.dump();
  r.clock("2026-06-03T12:12:00.000Z");
  await r.call("routine-results:resend", { agentId: "a1", runId: "run-10" });
  r.dump();

  // Destination changes stop the pending results of the routine; a restart marks the sends in flight as uncertain.
  r.clock("2026-06-03T13:00:00.000Z");
  r.setOutbound(null);
  run(r, "run-11", "r1", "a1", "succeeded", "2026-06-03T12:59:00.000Z", "d-11");
  r.setTurns("d-11", { turnIds: ["t-11"], waiting: false });
  r.setAnswer("a1", "t-11", "Pending one.");
  await r.sweep();
  r.dump();
  await r.call("routine-results:set-destination", local({ agentId: "a1", routineId: "r1", destination: null }));
  r.dump();
  await r.call("routine-results:destination", local({ agentId: "a1", routineId: "r1" }));
  r.sql("UPDATE routine_result_deliveries SET status = 'sending' WHERE run_id = ?", "run-9");
  await r.restart();
  await r.recover();
  r.dump();
  await r.call("routine-results:deliveries", { agentId: "a1", routineId: "r2" });
}

async function record(): Promise<Json[]> {
  const root = realpathSync(mkdtempSync(join(tmpdir(), "codebot-routine-results-")));
  const database = new CodeBotDatabase(join(root, "user-data"));
  await Effect.runPromise(database.initialize());
  const recorder = new Recorder(database);
  try {
    await recorder.start();
    await scenario(recorder);
  } finally {
    await Effect.runPromise(recorder.service.close());
    database.close();
    rmSync(root, { recursive: true, force: true });
  }
  return recorder.steps;
}

describe("routine result parity fixtures", () => {
  it("records the Electron answers", async () => {
    vi.useFakeTimers({ toFake: ["Date"] });
    let steps: Json[];
    try {
      steps = await record();
    } finally {
      vi.useRealTimers();
    }
    const text = `${JSON.stringify({ steps }, null, 1)}\n`;
    if (process.env.CODEBOT_WRITE_ROUTINE_RESULTS_FIXTURES === "1") {
      mkdirSync(join(FIXTURES, ".."), { recursive: true });
      writeFileSync(FIXTURES, text);
      return;
    }
    expect(JSON.parse(readFileSync(FIXTURES, "utf8"))).toEqual(JSON.parse(text));
  }, 60_000);
});
