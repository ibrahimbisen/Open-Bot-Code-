// @vitest-environment node
// biome-ignore-all lint/plugin: JSON payloads cross the bridge as generic records.
// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: fixture data is plain JSON; test agents are partial summaries.
// Makes the slice fixtures for the Rust database layer (crates/db/tests/slices/fixtures.json): memory search and paging,
// agent roster, and the usage tables. Each case is a script: seed SQL with fixed ids and times, then calls named like the
// `db:*` endpoints with the result the TypeScript code gave. `crates/db/tests/slices.rs` replays the script through
// `MainDb::call` on a fresh Rust database and requires the same results and the same table dumps.
// Run with CODEBOT_DB_WRITE_SLICE_FIXTURES=1 to write the file (Node 22+). Without it the test checks the file is current.
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { Effect } from "effect";
import { describe, expect, it, vi } from "vitest";
import { commitRemember } from "../../backend/agent-memory-backend";
import { AgentMemoryStore } from "../../backend/agent-memory-store";
import { CodeBotDatabase } from "../../backend/codebot-database";
import { recordUsageMessage, type UsageSample } from "../../backend/database/agent-usage";
import {
  recordDeletedThreadHistory,
  recordDeletedThreadMessage,
} from "../../backend/database/deleted-thread-messages";
import {
  storagePlacementPage,
  storageThreads,
  storageThreadSize,
} from "../../backend/database/storage-usage-queries";
import { refreshThreadOrder } from "../../backend/database/thread-message-order";
import { usageRecordParams } from "./db-usage";

// Ids made with `randomUUID` are counters, so scenarios that store them are reproducible.
vi.mock("node:crypto", async (importOriginal) => {
  const original = await importOriginal<typeof import("node:crypto")>();
  let counter = 0;
  return { ...original, randomUUID: () => `uuid-${String(++counter).padStart(6, "0")}` };
});

const FIXTURES = join(import.meta.dirname, "..", "..", "..", "crates", "db", "tests", "slices", "fixtures.json");

type Step =
  | { kind: "sql"; sql: string; params: (string | number | null)[] }
  | { kind: "call"; method: string; params: Record<string, unknown>; result: unknown }
  | { kind: "dump"; tables: Record<string, Record<string, unknown>[]> };

interface Scenario {
  name: string;
  steps: Step[];
}

const json = <T>(value: T): T => JSON.parse(JSON.stringify(value ?? null));

async function open(): Promise<{ database: CodeBotDatabase; close: () => void }> {
  const dir = mkdtempSync(join(tmpdir(), "codebot-slices-"));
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
  dump(tables: Record<string, string>): void {
    const out: Record<string, Record<string, unknown>[]> = {};
    for (const [table, query] of Object.entries(tables))
      out[table] = json(this.database.connection.prepare(query).all());
    this.steps.push({ kind: "dump", tables: out });
  }
}

const MEMORY_SQL = `INSERT INTO projection_agent_memories
  (memory_id, agent_id, text, normalized_text, origin, source_turn_id, created_at, updated_at, last_event_sequence, site)
  VALUES (?, ?, ?, ?, ?, ?, ?, ?, 0, ?)`;

async function memoryScenario(): Promise<Scenario> {
  const { database, close } = await open();
  try {
    const recorder = new Recorder(database);
    const store = new AgentMemoryStore(database);
    const rows: [string, string, string, string, string | null, string | null][] = [
      ["m01", "a1", "The user prefers dark mode in every editor", "manual", null, null],
      ["m02", "a1", "Deploys go through the staging server first", "automatic", "t1", "github.com"],
      ["m03", "a1", "Remember: coffee order is a flat white", "manual", null, null],
      ["m04", "a1", "東京のオフィスは渋谷にあります", "manual", null, null],
      ["m05", "a1", "Uses PostgreSQL migrations, never edits applied ones", "automatic", "t2", "example.com"],
      ["m06", "a1", "tokenizer settings live in the config folder", "automatic", "t3", "github.com"],
      ["m07", "a2", "Other agent memory about dark mode", "manual", null, null],
      ["m08", "a1", "Café ritual: ünïcode letters and 日本語テキスト mixed", "manual", null, null],
    ];
    for (let index = 0; index < 40; index++)
      rows.push([
        `p${String(index).padStart(2, "0")}`,
        "a3",
        `Paged memory ${index} ${"x".repeat(380)}`,
        "manual",
        null,
        null,
      ]);
    for (const [id, agent, text, origin, turn, site] of rows) {
      const minute = String(rows.findIndex((row) => row[0] === id) % 50).padStart(2, "0");
      const created = `2026-03-01T10:${minute}:00.000Z`;
      recorder.sql(MEMORY_SQL, id, agent, text, text.toLowerCase(), origin, turn, created, created, site);
    }
    recorder.sql(
      "UPDATE agent_memory_selections SET inclusion = 'essential', user_controlled = 1, revision = 2 WHERE memory_id = ?",
      "m03",
    );
    recorder.sql(
      "UPDATE projection_agent_memories SET updated_at = ? WHERE memory_id = ?",
      "2026-03-02T00:00:00.000Z",
      "m05",
    );
    const agent = (agentId: string) => ({ agentId });
    recorder.call("db:memory.list", agent("a1"), () => store.list("a1"));
    recorder.call("db:memory.get", { agentId: "a1", memoryId: "m02" }, () => store.get("a1", "m02"));
    recorder.call("db:memory.get", { agentId: "a2", memoryId: "m02" }, () => store.get("a2", "m02"));
    recorder.call("db:memory.count", agent("a1"), () => store.count("a1"));
    recorder.call("db:memory.listSelections", agent("a1"), () => store.listSelections("a1"));
    recorder.call("db:memory.selectionState", agent("a1"), () => store.selectionState("a1"));
    recorder.call("db:memory.listForSites", { agentId: "a1", sites: ["github.com", "example.com"], limit: 5 }, () =>
      store.listForSites("a1", ["github.com", "example.com"], 5),
    );
    recorder.call("db:memory.listForSites", { agentId: "a1", sites: [], limit: 5 }, () =>
      store.listForSites("a1", [], 5),
    );
    const queries: [string, number | undefined][] = [
      ["dark mode", undefined],
      ["dark", 1],
      ["postgres migrations", 5],
      ["tokenizing", 5],
      ["flat white coffee", 3],
      ["渋谷", 5],
      ["日本語", 5],
      ["unicode", 5],
      ["café", 5],
      ["nothing matches this", 5],
      ["", 5],
      ["  !!  ", 5],
      ["dark", 0],
      ["dark", 11],
      ["x".repeat(257), 5],
      ["paged memory", 10],
    ];
    for (const [query, limit] of queries) {
      const params = limit === undefined ? { agentId: "a1", query } : { agentId: "a1", query, limit };
      recorder.call("db:memory.search", params, () => store.search("a1", query, limit));
    }
    recorder.call("db:memory.search", { agentId: "a3", query: "paged memory", limit: 10 }, () =>
      store.search("a3", "paged memory", 10),
    );
    recorder.call("db:memory.listPage", { agentId: "a1", after: null }, () => store.listPage("a1", null));
    recorder.call("db:memory.listPage", { agentId: "a1", after: "m03" }, () => store.listPage("a1", "m03"));
    // Pages of an agent whose memories are too large for one page: follow the cursors.
    let cursor: string | null = null;
    for (let page = 0; page < 6; page++) {
      const after: string | null = cursor;
      const result = recorder.call("db:memory.listPage", { agentId: "a3", after }, () =>
        store.listPage("a3", after),
      ) as {
        nextCursor?: string | null;
      };
      cursor = result.nextCursor ?? null;
      if (cursor === null) break;
    }
    return { name: "memory", steps: recorder.steps };
  } finally {
    close();
  }
}

const memoryTables = (agentId: string) => ({
  [`memories:${agentId}`]: `SELECT m.text, m.origin, m.site, s.inclusion, s.user_controlled, s.revision
    FROM projection_agent_memories m JOIN agent_memory_selections s USING(memory_id) WHERE m.agent_id = '${agentId}' ORDER BY m.text`,
});

async function memoryWritesScenario(): Promise<Scenario> {
  const { database, close } = await open();
  try {
    const recorder = new Recorder(database);
    const store = new AgentMemoryStore(database);
    const seed = (agentId: string, id: string, text: string, origin: string, index: number) => {
      const at = `2026-06-01T10:${String(index).padStart(2, "0")}:00.000Z`;
      recorder.sql(MEMORY_SQL, id, agentId, text, text.toLowerCase(), origin, null, at, at, null);
    };
    // Agent b1: more text than the essential budget holds; selections are initialised by the budget rule.
    seed("b1", "m1", "alpha", "manual", 0);
    seed("b1", "m2", "beta", "automatic", 1);
    seed("b1", "m3", "gamma", "manual", 2);
    for (let index = 0; index < 22; index++)
      seed("b1", `big${index}`, `big ${index} ${"y".repeat(420)}`, index % 2 ? "manual" : "automatic", 3 + index);
    recorder.sql(
      "UPDATE agent_memory_selections SET inclusion = 'essential', user_controlled = 1 WHERE memory_id = ?",
      "m3",
    );
    recorder.callEffect("db:memory.initializeSelection", { agentId: "b1" }, () => store.initializeSelection("b1"));
    recorder.dump(memoryTables("b1"));
    // Agent b2: staged `remember` commits.
    seed("b2", "n1", "alpha", "manual", 0);
    seed("b2", "n2", "beta", "automatic", 1);
    recorder.callEffect("db:memory.initializeSelection", { agentId: "b2" }, () => store.initializeSelection("b2"));
    const commit = (params: Record<string, unknown>) => {
      recorder.callEffect("db:memory.commitRemember", params, () =>
        commitRemember(store as never, { createdMemories: [], ...params } as never),
      );
      recorder.dump(memoryTables("b2"));
    };
    const revision = (id: string) => store.getSelection("b2", id)?.revision;
    commit({ agentId: "b2", text: "delta", sourceTurnId: "t1", inclusion: "searchable" });
    commit({ agentId: "b2", text: "epsilon", sourceTurnId: "t1", inclusion: "essential", site: "example.com" });
    commit({
      agentId: "b2",
      memoryId: "n2",
      text: "beta two",
      sourceTurnId: "t2",
      inclusion: "essential",
      expectedSelectionRevision: revision("n2"),
    });
    // Wrong revision, a duplicate that was not announced, and a stale memory id change nothing.
    commit({
      agentId: "b2",
      memoryId: "n1",
      text: "alpha one",
      sourceTurnId: "t3",
      inclusion: "searchable",
      expectedSelectionRevision: 99,
    });
    commit({ agentId: "b2", text: "delta", sourceTurnId: "t3", inclusion: "essential" });
    commit({
      agentId: "b2",
      memoryId: "gone",
      text: "nothing",
      sourceTurnId: "t3",
      inclusion: "searchable",
      expectedSelectionRevision: 0,
    });
    // A duplicate the model saw (same text, matching revision) is accepted and merges.
    commit({
      agentId: "b2",
      memoryId: "n1",
      text: "beta two",
      sourceTurnId: "t4",
      inclusion: "searchable",
      expectedSelectionRevision: revision("n1"),
      duplicate: { memoryId: "n2", expectedRevision: revision("n2") },
    });
    // The user pins a memory; the agent may not change its inclusion.
    recorder.callEffect(
      "db:memory.setInclusions",
      {
        agentId: "b2",
        changes: [{ memoryId: "n2", inclusion: "searchable", expectedRevision: revision("n2") }],
        actor: "user",
      },
      () =>
        void store.setInclusions(
          "b2",
          [{ memoryId: "n2", inclusion: "searchable", expectedRevision: revision("n2") ?? 0 }],
          "user",
        ),
    );
    commit({
      agentId: "b2",
      memoryId: "n2",
      text: "beta three",
      sourceTurnId: "t5",
      inclusion: "essential",
      expectedSelectionRevision: revision("n2"),
    });
    return { name: "memory-writes", steps: recorder.steps };
  } finally {
    close();
  }
}

const AGENT_TABLES = {
  projection_agents:
    "SELECT agent_id, thread_id, model, updated_at, sort_order, agent_json, last_event_sequence FROM projection_agents ORDER BY agent_id",
  projection_threads: "SELECT * FROM projection_threads ORDER BY thread_id",
  orchestration_events:
    "SELECT sequence, command_id, aggregate_type, aggregate_id, event_type, payload_json FROM orchestration_events ORDER BY sequence",
  orchestration_command_receipts:
    "SELECT command_id, first_sequence, last_sequence, result_json FROM orchestration_command_receipts ORDER BY command_id",
  projection_agent_memories: "SELECT memory_id, agent_id, text FROM projection_agent_memories ORDER BY memory_id",
  agent_memory_selections: "SELECT memory_id, inclusion FROM agent_memory_selections ORDER BY memory_id",
  projection_agent_routines: "SELECT routine_id, agent_id, name FROM projection_agent_routines ORDER BY routine_id",
  projection_routine_webhooks: "SELECT routine_id, route_id FROM projection_routine_webhooks ORDER BY routine_id",
  projection_webhook_route_revocations: "SELECT route_id FROM projection_webhook_route_revocations ORDER BY route_id",
  agent_usage_records: "SELECT agent_id, record_id FROM agent_usage_records ORDER BY agent_id, record_id",
  agent_usage_activity: "SELECT agent_id, activity_id FROM agent_usage_activity ORDER BY agent_id, activity_id",
};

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

async function rosterScenario(): Promise<Scenario> {
  const { database, close } = await open();
  try {
    const recorder = new Recorder(database);
    const replace = (
      commandId: string,
      agents: { id: string }[],
      eventType: string,
      modelChange?: Record<string, unknown>,
    ) => {
      const params = {
        commandId,
        agentsJson: agents.map((entry) => JSON.stringify(entry)),
        eventType,
        payloadJson: JSON.stringify(modelChange ? { agents, modelChange } : { agents }),
      };
      recorder.call("db:roster.replace", params, () =>
        database.replaceAgents(commandId, agents as never, eventType, modelChange as never),
      );
      recorder.dump(AGENT_TABLES);
    };
    const reads = () => {
      recorder.call("db:roster.list", {}, () => ({
        agentsJson: database.listAgents().map((entry) => JSON.stringify(entry)),
      }));
      recorder.call("db:roster.latest", {}, () => ({
        agentsJson: database.latestRosterAgents().map((entry) => JSON.stringify(entry)),
      }));
      recorder.call("db:roster.unclaimedThreads", {}, () => database.unclaimedThreads());
    };
    const a = agent("a", "Alpha");
    const b = agent("b", "Beta", { effort: "high" });
    const c = agent("c", "Gamma", { threadId: null });
    reads();
    replace("roster:1", [a, b, c], "agents.synced");
    reads();
    // Reorder, change B, drop C: unchanged agents keep their rows, older roster events are pruned.
    const b2 = agent("b", "Beta renamed", { effort: "low", updatedAt: "2026-04-02T08:00:00.000Z" });
    replace("roster:2", [b2, a], "agents.synced");
    // A thread of an unknown agent is unclaimed until an agent owns it.
    recorder.sql(
      "INSERT INTO projection_threads (thread_id, agent_id, title, active_turn_id, created_at, updated_at, last_event_sequence) VALUES (?, ?, ?, NULL, ?, ?, 0)",
      "orphan-thread",
      "ghost",
      "Orphan",
      "2026-04-01T00:00:00.000Z",
      "2026-04-01T00:00:00.000Z",
    );
    reads();
    // A model change keeps its event through later pruning.
    const modelChange = {
      initiatingAgentId: "a",
      targetAgentId: "b",
      previous: { provider: "codex", model: "gpt-5", reasoningEffort: "low" },
      next: { provider: "codex", model: "gpt-5.5", reasoningEffort: "high" },
    };
    replace(
      "roster:3",
      [agent("b", "Beta renamed", { model: "gpt-5.5", updatedAt: "2026-04-03T08:00:00.000Z" }), a],
      "agent.model-changed",
      modelChange,
    );
    replace("roster:4", [a, agent("d", "Delta")], "agents.synced");
    // The same command again does nothing.
    replace("roster:4", [a], "agents.synced");
    // Same agents, thread title changed behind the roster's back: claim_thread_projection repairs it.
    recorder.sql("UPDATE projection_threads SET title = ? WHERE thread_id = ?", "stale", "thread-a");
    replace("roster:5", [a, agent("d", "Delta")], "agents.synced");
    reads();
    // hardDeleteAgent: agent "a" with a memory, usage, a routine with a webhook, and events to forget.
    recorder.sql(
      MEMORY_SQL,
      "mem-a",
      "a",
      "remember me",
      "remember me",
      "manual",
      null,
      "2026-04-01T00:00:00.000Z",
      "2026-04-01T00:00:00.000Z",
      null,
    );
    recorder.sql(
      MEMORY_SQL,
      "mem-d",
      "d",
      "keep me",
      "keep me",
      "manual",
      null,
      "2026-04-01T00:00:00.000Z",
      "2026-04-01T00:00:00.000Z",
      null,
    );
    recorder.sql(
      "INSERT INTO agent_usage_records (agent_id, record_id, session_id, turn_id, provider, model, occurred_at, tokens_json, estimated_cost_usd, rate_basis, recorded_at) VALUES (?, ?, 's', 't', 'p', 'm', ?, '{}', NULL, NULL, ?)",
      "a",
      "rec-a",
      "2026-04-01T00:00:00.000Z",
      "2026-04-01T00:00:00.000Z",
    );
    recorder.sql(
      "INSERT INTO agent_usage_activity VALUES (?, ?, 's', 't', 'p', 'm', 'turn', ?)",
      "a",
      "act-a",
      "2026-04-01T00:00:00.000Z",
    );
    recorder.sql(
      "INSERT INTO projection_agent_routines (routine_id, agent_id, name, instruction, active, timezone, created_at, updated_at, last_event_sequence) VALUES (?, ?, 'r', 'i', 1, 'UTC', ?, ?, 0)",
      "routine-a",
      "a",
      "2026-04-01T00:00:00.000Z",
      "2026-04-01T00:00:00.000Z",
    );
    recorder.sql(
      "INSERT INTO projection_routine_webhooks (routine_id, route_id, event_type, filters_json, secret_ciphertext, url, created_at, updated_at, last_event_sequence) VALUES (?, ?, NULL, '{}', 'x', NULL, ?, ?, 0)",
      "routine-a",
      "route-a",
      "2026-04-01T00:00:00.000Z",
      "2026-04-01T00:00:00.000Z",
    );
    const event =
      "INSERT INTO orchestration_events (event_id, command_id, aggregate_type, aggregate_id, event_type, occurred_at, payload_json) VALUES (?, ?, ?, ?, ?, ?, ?)";
    const receipt =
      "INSERT INTO orchestration_command_receipts (command_id, accepted_at, first_sequence, last_sequence, result_json) VALUES (?, ?, 0, 0, 'null')";
    recorder.sql(event, "ev-1", "cmd-usage-a", "agent-usage", "a", "usage.recorded", "2026-04-01T00:00:00.000Z", "{}");
    recorder.sql(receipt, "cmd-usage-a", "2026-04-01T00:00:00.000Z");
    recorder.sql(
      event,
      "ev-2",
      "cmd-site-a",
      "hosted-site-terminal",
      "site-1",
      "hosted-site.terminal-pending",
      "2026-04-01T00:00:00.000Z",
      '{"agentId":"a"}',
    );
    recorder.sql(receipt, "cmd-site-a", "2026-04-01T00:00:00.000Z");
    recorder.sql(
      event,
      "ev-3",
      "cmd-site-d",
      "hosted-site-terminal",
      "site-2",
      "hosted-site.terminal-pending",
      "2026-04-01T00:00:00.000Z",
      '{"botId":"d"}',
    );
    recorder.sql(receipt, "cmd-site-d", "2026-04-01T00:00:00.000Z");
    recorder.sql(
      event,
      "ev-4",
      "cmd-mem-a",
      "agent-memory",
      "mem-a",
      "agent-memory.saved",
      "2026-04-01T00:00:00.000Z",
      "{}",
    );
    recorder.sql(receipt, "cmd-mem-a", "2026-04-01T00:00:00.000Z");
    const remaining = [agent("d", "Delta")];
    recorder.call(
      "db:roster.hardDelete",
      {
        commandId: "roster:del",
        agentId: "a",
        threadId: "thread-a",
        payloadJson: JSON.stringify({ agents: remaining }),
      },
      () => database.hardDeleteAgent("roster:del", "a", "thread-a", remaining as never),
    );
    recorder.dump(AGENT_TABLES);
    reads();
    return { name: "roster", steps: recorder.steps };
  } finally {
    close();
  }
}

const USAGE_TABLES = {
  agent_usage_activity:
    "SELECT agent_id, activity_id, session_id, turn_id, provider, model, kind FROM agent_usage_activity ORDER BY agent_id, activity_id",
  agent_usage_skill_loads: "SELECT * FROM agent_usage_skill_loads ORDER BY agent_id, load_id",
  agent_usage_checkpoints:
    "SELECT agent_id, counter_id, tokens_json FROM agent_usage_checkpoints ORDER BY agent_id, counter_id",
  agent_usage_records:
    "SELECT agent_id, record_id, session_id, turn_id, provider, model, occurred_at, tokens_json, estimated_cost_usd, rate_basis FROM agent_usage_records ORDER BY agent_id, record_id",
};

async function usageScenario(): Promise<Scenario> {
  const { database, close } = await open();
  try {
    const recorder = new Recorder(database);
    const record = `INSERT INTO agent_usage_records
      (agent_id, record_id, session_id, turn_id, provider, model, occurred_at, tokens_json, estimated_cost_usd, rate_basis, recorded_at)
      VALUES (?, ?, ?, ?, ?, ?, ?, ?, NULL, NULL, ?)`;
    const seeds: [string, string, string, string, string, string, string][] = [
      ["a1", "r1", "s1", "t1", "claude", "sonnet", '{"uncachedInput":10,"cachedInput":5,"cacheCreation":0,"output":7}'],
      ["a1", "r2", "s1", "t1", "claude", "sonnet", '{"uncachedInput":1,"cachedInput":0,"cacheCreation":2,"output":3}'],
      ["a1", "r3", "s1", "t1", "claude", "opus", '{"uncachedInput":4,"cachedInput":4,"cacheCreation":4,"output":null}'],
      ["a1", "r4", "s1", "t1", "claude", "opus", '{"uncachedInput":4,"cachedInput":4,"cacheCreation":4,"output":9}'],
      ["a1", "r5", "s1", "t2", "codex", "gpt-5", '{"uncachedInput":99,"cachedInput":0,"cacheCreation":0,"output":1}'],
      ["a2", "r6", "s9", "t1", "codex", "gpt-5", '{"uncachedInput":50,"cachedInput":0,"cacheCreation":0,"output":1}'],
    ];
    for (const [agentId, id, session, turn, provider, model, tokens] of seeds)
      recorder.sql(
        record,
        agentId,
        id,
        session,
        turn,
        provider,
        model,
        "2026-05-01T12:00:00.000Z",
        tokens,
        "2026-05-01T12:00:00.000Z",
      );
    recorder.sql(
      record,
      "a1",
      "old",
      "s1",
      "t1",
      "claude",
      "sonnet",
      "2026-04-01T12:00:00.000Z",
      '{"uncachedInput":1000,"cachedInput":0,"cacheCreation":0,"output":0}',
      "2026-04-01T12:00:00.000Z",
    );
    recorder.sql(
      "INSERT INTO agent_usage_activity VALUES (?, ?, ?, ?, ?, ?, 'turn', ?)",
      "a1",
      "turn:s1:t1",
      "s1",
      "t1",
      "claude",
      "sonnet",
      "2026-05-01T12:00:00.000Z",
    );
    const turn = { agentId: "a1", sessionId: "s1", turnId: "t1" };
    recorder.call("db:usage.turnModel", turn, () => database.usage.turnModel("a1", "s1", "t1"));
    recorder.call("db:usage.turnModel", { ...turn, turnId: "none" }, () =>
      database.usage.turnModel("a1", "s1", "none"),
    );
    recorder.call("db:usage.reroute", { ...turn, model: "haiku" }, () =>
      database.usage.reroute("a1", "s1", "t1", "haiku"),
    );
    recorder.call("db:usage.turnModel", turn, () => database.usage.turnModel("a1", "s1", "t1"));
    recorder.call("db:usage.startTurn", { ...turn, turnId: "t3", provider: "grok", model: "grok-4" }, () =>
      database.usage.startTurn("a1", "s1", "t3", "grok", "grok-4"),
    );
    // A second start for the same turn is ignored.
    recorder.call("db:usage.startTurn", { ...turn, turnId: "t3", provider: "grok", model: "other" }, () =>
      database.usage.startTurn("a1", "s1", "t3", "grok", "other"),
    );
    for (const [agentId, turnId, since] of [
      ["a1", "t1", "2026-05-01T00:00:00.000Z"],
      ["a1", "t1", "2026-03-01T00:00:00.000Z"],
      ["a1", "t2", "2026-05-01T00:00:00.000Z"],
      ["a1", "none", "2026-05-01T00:00:00.000Z"],
      ["a2", "t1", "2026-05-01T00:00:00.000Z"],
    ] as const)
      recorder.call("db:usage.readTurn", { agentId, turnId, since }, () =>
        database.usage.readTurn(agentId, turnId, since),
      );
    // Skill loads: TypeScript prices them; the fixture keeps the price it computed and the Rust side stores it.
    const skill = {
      agentId: "a1",
      sessionId: "s1",
      turnId: "t1",
      itemId: "item-1",
      provider: "claude",
      model: "claude-sonnet-5-5",
      skill: "pdf",
      tokens: 1200,
      occurredAt: "2026-05-01T12:30:00.000Z",
    };
    for (const sample of [
      skill,
      skill,
      { ...skill, itemId: "item-2", tokens: null },
      { ...skill, itemId: "item-3", provider: "nobody", model: "nothing", tokens: 50 },
    ]) {
      database.usage.recordSkillLoad(sample);
      const stored = database.connection
        .prepare("SELECT estimated_cost_usd AS cost FROM agent_usage_skill_loads WHERE agent_id = ? AND load_id = ?")
        .get(sample.agentId, JSON.stringify([sample.sessionId, sample.itemId, sample.skill])) as {
        cost: number | null;
      };
      recorder.steps.push({
        kind: "call",
        method: "db:usage.recordSkillLoad",
        params: { ...sample, cost: stored.cost },
        result: null,
      });
    }
    // record: baselines, deltas, replays, null counters, reported costs and the cost counter.
    const base = { agentId: "u1", sessionId: "us1", provider: "claude", model: "claude-sonnet-5-5" };
    const tk = (a: number | null, b: number | null, c: number | null, d: number | null) => ({
      uncachedInput: a,
      cachedInput: b,
      cacheCreation: c,
      output: d,
    });
    const at = (n: number) => `2026-05-02T10:0${n}:00.000Z`;
    recorder.sql(
      "INSERT INTO agent_usage_activity VALUES (?, ?, ?, ?, ?, ?, 'turn', ?)",
      "u1",
      "turn:us1:ut2",
      "us1",
      "ut2",
      "claude",
      "claude-sonnet-5-5",
      at(5),
    );
    const samples: UsageSample[] = [
      { ...base, turnId: "baseline", counterId: "c1", tokens: tk(100, 50, 0, 20), baseline: true },
      { ...base, turnId: "ut1", counterId: "c1", tokens: tk(150, 60, 0, 40), baseline: false, occurredAt: at(1) },
      { ...base, turnId: "ut1", counterId: "c1", tokens: tk(150, 60, 0, 40), baseline: false, occurredAt: at(1) },
      { ...base, turnId: "ut2", counterId: "c1", tokens: tk(200, null, 0, 50), baseline: false },
      { ...base, turnId: "ut3", counterId: "c1", tokens: tk(190, 70, 5, 60), baseline: false, occurredAt: at(3) },
      {
        ...base,
        provider: "opencode",
        model: "x",
        turnId: "baseline",
        counterId: "c2",
        tokens: tk(10, 0, 0, 5),
        baseline: true,
        reportedCost: 0.5,
      },
      {
        ...base,
        provider: "opencode",
        model: "x",
        turnId: "ut4",
        counterId: "c2",
        tokens: tk(30, 0, 0, 9),
        baseline: false,
        reportedCost: 0.75,
        occurredAt: at(4),
      },
      {
        ...base,
        provider: "opencode",
        model: "x",
        turnId: "ut5",
        counterId: "c2",
        tokens: tk(30, 0, 0, 9),
        baseline: false,
        reportedCost: 0.75,
        zeroCostUnpriced: true,
        occurredAt: at(4),
      },
      {
        ...base,
        provider: "grok",
        model: "grok-4",
        sessionId: "us2",
        turnId: "ut6",
        counterId: "c3",
        costCounterId: "c3:cost",
        tokens: tk(5, 0, 0, 5),
        baseline: false,
        previousTokens: tk(0, 0, 0, 0),
        reportedCost: 1,
        occurredAt: at(6),
      },
      {
        ...base,
        provider: "grok",
        model: "grok-4",
        sessionId: "us2",
        turnId: "ut7",
        counterId: "c3",
        costCounterId: "c3:cost",
        tokens: tk(9, 0, 0, 11),
        baseline: false,
        reportedCost: 1.5,
        occurredAt: at(7),
      },
      {
        ...base,
        agentId: "u2",
        turnId: "ut8",
        counterId: "c9",
        tokens: tk(7, 7, 7, 7),
        baseline: false,
        previousTokens: tk(1, 1, 1, 1),
        lastRequestInputTokens: 21,
        occurredAt: at(8),
      },
    ];
    for (const sample of samples) {
      database.usage.record(sample);
      recorder.steps.push({
        kind: "call",
        method: "db:usage.record",
        params: usageRecordParams(sample),
        result: "<ignore>",
      });
    }
    recorder.dump(USAGE_TABLES);
    for (const [agentId, turnId, since] of [
      ["u1", "ut1", "2026-05-02T00:00:00.000Z"],
      ["u1", "ut2", "2026-05-02T00:00:00.000Z"],
      ["u1", "ut4", "2026-05-02T00:00:00.000Z"],
      ["u1", "ut3", "2026-06-01T00:00:00.000Z"],
      ["u2", "ut8", "2026-05-02T00:00:00.000Z"],
      ["u1", "nope", "2026-05-02T00:00:00.000Z"],
    ] as const)
      recorder.call("db:usage.readTurnTotals", { agentId, turnId, since }, () =>
        database.usage.readTurnTotals(agentId, turnId, since),
      );
    // recordUsageMessage: the statement itself (its caller stays in the TS conversation transaction).
    const message = {
      id: "msg-1",
      author: "assistant",
      status: "completed",
      turnId: "ut1",
      createdAt: "2099-01-01T00:00:00.000Z",
    };
    recordUsageMessage(database.connection, "u1", message as never, "claude", "claude-sonnet-5-5");
    recorder.steps.push({
      kind: "call",
      method: "db:usage.recordUsageMessage",
      params: {
        agentId: "u1",
        messageId: "msg-1",
        turnId: "ut1",
        provider: "claude",
        model: "claude-sonnet-5-5",
        kind: "assistant",
        createdAt: message.createdAt,
      },
      result: "<ignore>",
    });
    recorder.dump(USAGE_TABLES);
    return { name: "usage", steps: recorder.steps };
  } finally {
    close();
  }
}

const THREAD_TABLES = {
  projection_thread_summaries:
    "SELECT summary_id, thread_id, through_message_id, summary_text, estimated_tokens, created_at, last_event_sequence FROM projection_thread_summaries ORDER BY summary_id",
  orchestration_events:
    "SELECT sequence, command_id, aggregate_type, aggregate_id, event_type, payload_json FROM orchestration_events ORDER BY sequence",
  orchestration_command_receipts:
    "SELECT command_id, first_sequence, last_sequence, result_json FROM orchestration_command_receipts ORDER BY command_id",
};

async function threadsScenario(): Promise<Scenario> {
  const { database, close } = await open();
  vi.useFakeTimers({ toFake: ["Date"] });
  try {
    const recorder = new Recorder(database);
    for (const threadId of ["th1", "th2"])
      recorder.sql(
        "INSERT INTO projection_threads (thread_id, agent_id, title, active_turn_id, created_at, updated_at, last_event_sequence) VALUES (?, 'ag', 'T', NULL, ?, ?, 0)",
        threadId,
        "2026-07-01T00:00:00.000Z",
        "2026-07-01T00:00:00.000Z",
      );
    for (const [index, [threadId, through, text, tokens]] of [
      ["th1", "m1", "First summary", 120],
      ["th1", null, "Second summary, newer", 340],
      ["th2", "m9", "Other thread — ünïcode 日本語", 7],
    ].entries() as IterableIterator<[number, [string, string | null, string, number]]>) {
      vi.setSystemTime(new Date(`2026-07-01T10:0${index}:00.000Z`));
      const saved = database.saveThreadSummary(threadId, through, text, tokens);
      recorder.steps.push({
        kind: "call",
        method: "db:threads.saveSummary",
        params: { ...saved, payloadJson: JSON.stringify(saved) },
        result: json(saved),
      });
    }
    recorder.dump(THREAD_TABLES);
    for (const threadId of ["th1", "th2", "none"])
      recorder.call("db:threads.latestSummary", { threadId }, () => database.latestThreadSummary(threadId));
    return { name: "threads", steps: recorder.steps };
  } finally {
    vi.useRealTimers();
    close();
  }
}

const THREAD_MESSAGE_TABLES = {
  projection_thread_messages:
    "SELECT thread_id, message_id, turn_id, author, status, item_type, created_at, ordinal, message_json, last_event_sequence, group_start, group_first, group_id, turn_rank FROM projection_thread_messages ORDER BY thread_id, message_id",
  projection_pinned_thread_messages:
    "SELECT thread_id, message_id, pinned_at, pinned_by_kind, pinned_by_id, pinned_by_name FROM projection_pinned_thread_messages ORDER BY thread_id, message_id",
  projection_deleted_thread_messages:
    "SELECT thread_id, message_id, deleted_at FROM projection_deleted_thread_messages ORDER BY thread_id, message_id",
  projection_thread_reads:
    "SELECT thread_id, member_id, through_message_id, updated_at FROM projection_thread_reads ORDER BY thread_id, member_id",
  projection_thread_read_baselines:
    "SELECT thread_id, through_message_id, initialized_at FROM projection_thread_read_baselines ORDER BY thread_id",
  projection_thread_activities:
    "SELECT activity_id, thread_id, activity_type, payload_json FROM projection_thread_activities ORDER BY activity_id",
  orchestration_events:
    "SELECT sequence, command_id, aggregate_type, aggregate_id, event_type, payload_json FROM orchestration_events ORDER BY sequence",
};

async function threadMessagesScenario(): Promise<Scenario> {
  const { database, close } = await open();
  try {
    const recorder = new Recorder(database);
    for (const threadId of ["th1", "th2"])
      recorder.sql(
        "INSERT INTO projection_threads (thread_id, agent_id, title, active_turn_id, created_at, updated_at, last_event_sequence) VALUES (?, 'ag', 'T', NULL, ?, ?, 0)",
        threadId,
        "2026-07-01T00:00:00.000Z",
        "2026-07-01T00:00:00.000Z",
      );
    const at = (time: string) => `2026-07-01T${time}.000Z`;
    const message = (id: string, author: string, time: string, extra: Record<string, unknown> = {}) => ({
      id,
      text: `text of ${id}`,
      createdAt: at(time),
      author,
      status: "completed",
      ...extra,
    });
    const rows: [string, Record<string, unknown>][] = [
      ["th1", message("m1", "user", "10:00:00", { turnId: "t1" })],
      ["th1", message("m2", "assistant", "10:01:00", { turnId: "t1", itemType: "commentary" })],
      ["th1", message("m3", "assistant", "10:02:00", { turnId: "t1", text: "Hello there, Hello" })],
      ["th1", message("m4", "user", "10:01:30", { turnId: "t1", steered: true })],
      ["th1", message("m5", "user", "09:00:00", { text: "plain" })],
      ["th1", message("m6", "assistant", "10:05:00", { turnId: "t2", itemType: "question_prompt" })],
      ["th1", message("m7", "user", "10:06:00", { turnId: "t2" })],
      ["th1", message("m8", "user", "10:07:00", { turnId: "t2" })],
      ["th1", message("m10", "agent", "10:08:00", { turnId: "t3", exchange: { direction: "incoming" } })],
      ["th1", message("m11", "assistant", "10:09:00", { turnId: "t3", itemType: "plan" })],
      ["th2", message("n1", "user", "11:00:00", { turnId: "u1", text: "hello in thread two" })],
      ["th2", message("n2", "assistant", "11:00:30", { turnId: "u1", text: "Ünïcode HELLO" })],
    ];
    rows.forEach(([threadId, value], ordinal) => {
      recorder.sql(
        `INSERT INTO projection_thread_messages
          (thread_id, message_id, turn_id, author, status, item_type, created_at, ordinal, message_json, last_event_sequence)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, 0)`,
        threadId,
        String(value.id),
        typeof value.turnId === "string" ? value.turnId : null,
        String(value.author),
        "completed",
        typeof value.itemType === "string" ? value.itemType : null,
        String(value.createdAt),
        ordinal,
        JSON.stringify(value),
      );
    });
    // A stored message in the legacy key form (botId) still decodes.
    recorder.sql(
      "INSERT INTO projection_thread_messages (thread_id, message_id, turn_id, author, status, item_type, created_at, ordinal, message_json, last_event_sequence) VALUES (?, ?, NULL, 'assistant', 'completed', NULL, ?, 50, ?, 0)",
      "th2",
      "legacy",
      at("12:00:00"),
      JSON.stringify({
        id: "legacy",
        text: "old hello",
        createdAt: at("12:00:00"),
        author: "assistant",
        status: "completed",
        senderBotId: "ag",
        replyToMessageId: "",
      }),
    );
    for (const threadId of ["th1", "th2"]) {
      recorder.callEffect("db:threads.refreshOrder", { threadId }, () =>
        refreshThreadOrder(database.connection, threadId),
      );
    }
    recorder.dump({ projection_thread_messages: THREAD_MESSAGE_TABLES.projection_thread_messages });

    const people = { kind: "person", sender: { id: "u-1", name: "Una" } } as const;
    const pins: [string, string, string, Parameters<CodeBotDatabase["pinThreadMessage"]>[3]][] = [
      ["th1", "m1", at("13:00:00"), { kind: "agent", agentId: "ag" }],
      ["th1", "m3", at("13:01:00"), people],
      ["th1", "m5", at("13:02:00"), { kind: "person", sender: null }],
      ["th1", "m3", at("13:03:00"), { kind: "agent", agentId: "ag" }],
      ["th2", "legacy", at("13:04:00"), people],
      ["th2", "n2", at("13:05:00"), people],
    ];
    for (const [threadId, messageId, pinnedAt, pinnedBy] of pins)
      recorder.callEffect("db:threads.pin", { threadId, messageId, pinnedAt, pinnedBy }, () =>
        database.pinThreadMessage(threadId, messageId, pinnedAt, pinnedBy),
      );
    recorder.dump({ projection_pinned_thread_messages: THREAD_MESSAGE_TABLES.projection_pinned_thread_messages });
    recorder.call("db:threads.pinnedMessages", { threadIds: ["th1", "th2"], limit: 10 }, () =>
      database.pinnedThreadMessages(["th1", "th2"], 10),
    );
    recorder.call("db:threads.pinnedMessages", { threadIds: ["th1"], limit: 1 }, () =>
      database.pinnedThreadMessages(["th1"], 1),
    );
    recorder.call("db:threads.pinnedMessages", { threadIds: [], limit: 5 }, () => database.pinnedThreadMessages([], 5));
    for (const threadId of ["th1", "th2", "none"])
      recorder.call("db:threads.pinnedCount", { threadId }, () => database.pinnedThreadMessageCount(threadId));
    for (const [threadId, messageId] of [
      ["th1", "m1"],
      ["th1", "m3"],
      ["th1", "m5"],
      ["th1", "m2"],
    ] as const)
      recorder.call("db:threads.pinner", { threadId, messageId }, () =>
        database.threadMessagePinner(threadId, messageId),
      );
    for (const [threadId, quote, limit] of [
      ["th1", "hello", 5],
      ["th2", "HELLO", 5],
      ["th2", "ünï", 5],
      ["th1", "absent", 5],
      ["th2", "hello", 2],
    ] as const)
      recorder.call("db:threads.messagesContaining", { threadId, quote, limit }, () =>
        database.threadMessagesContaining(threadId, quote, limit),
      );

    // Deletions: read marks, events carrying the message, activities.
    recorder.sql(
      "INSERT INTO projection_thread_reads (thread_id, member_id, through_message_id, updated_at) VALUES (?, ?, ?, ?)",
      "th1",
      "me",
      "m3",
      at("14:00:00"),
    );
    recorder.sql(
      "INSERT INTO projection_thread_reads (thread_id, member_id, through_message_id, updated_at) VALUES (?, ?, ?, ?)",
      "th1",
      "you",
      "m8",
      at("14:00:00"),
    );
    recorder.sql(
      "INSERT INTO projection_thread_read_baselines (thread_id, through_message_id, initialized_at) VALUES (?, ?, ?)",
      "th1",
      "m3",
      at("14:00:00"),
    );
    const m = (id: string) => rows.find(([, value]) => value.id === id)?.[1];
    const events: [string, unknown][] = [
      [
        "thread.snapshot",
        { detail: {}, snapshot: { agentId: "ag", threadId: "th1", activeTurnId: null, revision: 3, messages: [m("m1"), m("m3")] } },
      ],
      ["thread.appended", { detail: {}, appendedMessage: m("m3"), activeTurnId: null }],
      ["thread.changed", { changedMessages: [m("m3"), m("m2")], removedMessageIds: [] }],
      ["thread.streamed", { detail: {}, streamedMessage: m("m3"), activeTurnId: "t1" }],
      ["thread.imported", { importedMessage: m("m3"), changedMessages: [m("m1")] }],
      ["thread.other", { detail: { note: "mentions m3 only in text" }, appendedMessage: m("m2") }],
    ];
    events.forEach(([eventType, payload], index) => {
      recorder.sql(
        "INSERT INTO orchestration_events (event_id, command_id, aggregate_type, aggregate_id, event_type, occurred_at, payload_json) VALUES (?, ?, 'thread', 'th1', ?, ?, ?)",
        `ev-${index}`,
        `cmd-${index}`,
        eventType,
        at("14:30:00"),
        JSON.stringify(payload),
      );
    });
    for (const [index, [threadId, payload]] of [
      ["th1", { snapshot: { messages: [m("m1"), m("m2")] } }],
      ["th1", { appendedMessage: m("m1") }],
      ["th2", { importedMessage: m("n1") }],
    ].entries() as IterableIterator<[number, [string, unknown]]>) {
      recorder.sql(
        "INSERT INTO projection_thread_activities (activity_id, thread_id, turn_id, activity_type, payload_json, created_at, last_event_sequence) VALUES (?, ?, NULL, 'a', ?, ?, 0)",
        `act-${index}`,
        threadId,
        JSON.stringify(payload),
        at("14:31:00"),
      );
    }
    recorder.callEffect("db:threads.recordDeletedMessage", { threadId: "th1", messageId: "m3", deletedAt: at("15:00:00") }, () =>
      recordDeletedThreadMessage(database.connection, "th1", "m3", at("15:00:00")),
    );
    recorder.dump({
      projection_deleted_thread_messages: THREAD_MESSAGE_TABLES.projection_deleted_thread_messages,
      projection_pinned_thread_messages: THREAD_MESSAGE_TABLES.projection_pinned_thread_messages,
      projection_thread_reads: THREAD_MESSAGE_TABLES.projection_thread_reads,
      projection_thread_read_baselines: THREAD_MESSAGE_TABLES.projection_thread_read_baselines,
      orchestration_events: THREAD_MESSAGE_TABLES.orchestration_events,
    });
    recorder.callEffect("db:threads.recordDeletedMessage", { threadId: "th1", messageId: "m6", deletedAt: at("15:01:00") }, () =>
      recordDeletedThreadMessage(database.connection, "th1", "m6", at("15:01:00")),
    );
    recorder.callEffect("db:threads.recordDeletedHistory", { threadId: "th1", deletedAt: at("15:02:00") }, () =>
      recordDeletedThreadHistory(database.connection, "th1", at("15:02:00")),
    );
    recorder.dump(THREAD_MESSAGE_TABLES);
    recorder.call("db:threads.deletedIds", { threadId: "th1" }, () => [...database.deletedConversationMessageIds("th1")]);
    recorder.call("db:threads.messageIds", { threadId: "th1" }, () => database.threadMessageIds("th1"));
    return { name: "thread-messages", steps: recorder.steps };
  } finally {
    close();
  }
}

const THREAD_MISC_TABLES = {
  projection_provider_sessions:
    "SELECT id, thread_id, provider, external_session_id, model, effort, state, created_at, updated_at, resume_cursor, last_event_sequence FROM projection_provider_sessions ORDER BY id",
  orchestration_events:
    "SELECT sequence, command_id, aggregate_type, aggregate_id, event_type, payload_json FROM orchestration_events ORDER BY sequence",
  orchestration_command_receipts:
    "SELECT command_id, first_sequence, last_sequence, result_json FROM orchestration_command_receipts ORDER BY command_id",
};

async function threadMiscScenario(): Promise<Scenario> {
  const { database, close } = await open();
  vi.useFakeTimers({ toFake: ["Date"] });
  try {
    const recorder = new Recorder(database);
    const at = (time: string) => `2026-08-01T${time}.000Z`;
    for (const [threadId, agentId] of [
      ["th1", "ag"],
      ["th2", "ag"],
      ["th3", "bg"],
    ])
      recorder.sql(
        "INSERT INTO projection_threads (thread_id, agent_id, title, active_turn_id, created_at, updated_at, last_event_sequence) VALUES (?, ?, ?, NULL, ?, ?, 0)",
        threadId ?? "",
        agentId ?? "",
        `Title ${threadId}`,
        at("00:00:00"),
        at("00:00:00"),
      );
    // Provider sessions.
    const bind = (threadId: string, provider: "codex" | "claude", external: string, time: string) => {
      vi.setSystemTime(new Date(at(time)));
      const input = { threadId, provider, externalSessionId: external, model: "m-1", effort: "high" } as const;
      const session = database.bindProviderSession(input);
      recorder.steps.push({
        kind: "call",
        method: "db:threads.sessions.bind",
        params: { session, payloadJson: JSON.stringify(session) },
        result: json(session),
      });
    };
    bind("th1", "codex", "ext-1", "01:00:00");
    bind("th1", "claude", "ext-2", "01:01:00");
    bind("th2", "claude", "ext-3", "01:02:00");
    bind("th3", "codex", "ext-4", "01:03:00");
    bind("th1", "claude", "ext-2", "01:04:00");
    recorder.dump(THREAD_MISC_TABLES);
    const [sessionOf2] = database.listProviderSessions("th2");
    vi.setSystemTime(new Date(at("02:00:00")));
    database.updateProviderSessionConfig(sessionOf2?.id ?? "", "th2", "m-2", "low");
    recorder.steps.push({
      kind: "call",
      method: "db:threads.sessions.updateConfig",
      params: { sessionId: sessionOf2?.id, threadId: "th2", model: "m-2", effort: "low", now: at("02:00:00") },
      result: "<ignore>",
    });
    vi.setSystemTime(new Date(at("02:30:00")));
    database.deactivateProviderSessions("th1");
    const command = database.connection
      .prepare("SELECT command_id FROM orchestration_events ORDER BY sequence DESC LIMIT 1")
      .get() as { command_id: string };
    recorder.steps.push({
      kind: "call",
      method: "db:threads.sessions.deactivate",
      params: { threadId: "th1", commandId: command.command_id, now: at("02:30:00") },
      result: "<ignore>",
    });
    // A thread without an active session changes nothing.
    database.deactivateProviderSessions("th1");
    recorder.steps.push({
      kind: "call",
      method: "db:threads.sessions.deactivate",
      params: { threadId: "th1", commandId: "unused", now: at("02:31:00") },
      result: "<ignore>",
    });
    recorder.dump(THREAD_MISC_TABLES);
    for (const [threadId, provider] of [
      ["th1", "claude"],
      ["th2", "claude"],
      ["th3", "codex"],
      ["th3", "claude"],
    ] as const)
      recorder.call("db:threads.sessions.active", { threadId, provider }, () =>
        database.activeProviderSession(threadId, provider),
      );
    for (const threadId of ["th1", "th2", "none"])
      recorder.call("db:threads.sessions.list", { threadId }, () => database.listProviderSessions(threadId));
    recorder.call("db:threads.sessions.ids", {}, () => database.listProviderSessionIds());
    recorder.call("db:threads.sessions.ids", { externalSessionId: "ext-2" }, () =>
      database.listProviderSessionIds("ext-2"),
    );
    recorder.call("db:threads.sessions.externalIds", {}, () => database.listExternalSessionIds());
    recorder.call("db:threads.sessions.activeThreads", { agentId: "ag" }, () =>
      database.activeProviderSessionThreads("ag"),
    );
    recorder.call("db:threads.sessions.activeThreads", { agentId: "bg" }, () =>
      database.activeProviderSessionThreads("bg"),
    );

    // Storage usage.
    const message = (id: string, author: string, time: string, extra: Record<string, unknown> = {}) => ({
      id,
      text: `text of ${id}`,
      createdAt: at(time),
      author,
      status: "completed",
      ...extra,
    });
    const rows: [string, Record<string, unknown>][] = [
      ["th1", message("a1", "user", "03:00:00", { turnId: "t1" })],
      ["th1", message("a2", "assistant", "03:01:00", { turnId: "t1", text: "ünïcode answer 日本語" })],
      ["th1", message("a3", "system", "03:02:00", { itemType: "context-reset", source: "system" })],
      ["th1", message("a4", "user", "03:03:00", { turnId: "t2" })],
      ["th1", message("a5", "assistant", "03:04:00", { turnId: "t2", delivery: undefined })],
      ["th1", message("a6", "user", "03:05:00", { text: "plain" })],
      ["th2", message("b1", "user", "04:00:00", { turnId: "u1" })],
    ];
    rows.forEach(([threadId, value], ordinal) => {
      recorder.sql(
        `INSERT INTO projection_thread_messages
          (thread_id, message_id, turn_id, author, status, item_type, created_at, ordinal, message_json, last_event_sequence)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, 0)`,
        threadId,
        String(value.id),
        typeof value.turnId === "string" ? value.turnId : null,
        String(value.author),
        "completed",
        typeof value.itemType === "string" ? value.itemType : null,
        String(value.createdAt),
        ordinal,
        JSON.stringify(value),
      );
    });
    recorder.callEffect("db:threads.refreshOrder", { threadId: "th1" }, () =>
      refreshThreadOrder(database.connection, "th1"),
    );
    recorder.callEffect("db:threads.refreshOrder", { threadId: "th2" }, () =>
      refreshThreadOrder(database.connection, "th2"),
    );
    const activeSession = database.activeProviderSession("th2", "claude");
    recorder.sql(
      "INSERT INTO projection_turns (turn_id, thread_id, provider_session_id, status, started_at, completed_at, last_event_sequence) VALUES (?, ?, ?, 'completed', ?, NULL, 0)",
      "t2",
      "th1",
      activeSession?.id ?? null,
      at("03:00:00"),
    );
    for (const [id, owner, created] of [
      ["th1:a1:att1", "th1:a1", "03:00:10"],
      ["th1:a1:att2", "th1:a1", "03:00:11"],
      ["th1:a2:x", "th1:a2", "03:01:10"],
      ["broken", "nosep", "03:01:20"],
      ["th2:b1:att1", "th2:b1", "04:00:10"],
      ["th2:b1:mismatch", "th9:b1", "04:00:11"],
    ] as const)
      recorder.sql(
        "INSERT INTO projection_attachments (attachment_id, owner_kind, owner_id, name, path, metadata_json, created_at, last_event_sequence) VALUES (?, 'thread-message', ?, 'n', '', '{}', ?, 0)",
        id,
        owner,
        at(created),
      );
    recorder.call("db:threads.storage.threads", {}, () => storageThreads(database.connection));
    recorder.call("db:threads.storage.threads", { agentId: "ag" }, () => storageThreads(database.connection, "ag"));
    for (const threadId of ["th1", "th2", "none"])
      recorder.call("db:threads.storage.threadSize", { threadId }, () =>
        storageThreadSize(database.connection, threadId),
      );
    for (const [afterId, limit] of [
      ["", 500],
      ["", 2],
      ["th1:a1:att2", 2],
      ["zzz", 5],
    ] as const)
      recorder.call("db:threads.storage.placementPage", { afterId, limit }, () =>
        storagePlacementPage(database.connection, afterId, limit),
      );

    // Agent history.
    const history = (selection: Record<string, unknown>, agentId = "ag", threadId = "th1") =>
      recorder.call("db:threads.history.read", { agentId, threadId, selection }, () =>
        database.readAgentHistory(agentId, threadId, selection as never),
      );
    history({ limit: 10 });
    history({ limit: 10, acrossResets: true });
    history({ limit: 2 });
    history({ limit: 10, before: "a5" });
    history({ limit: 10, before: "a2", acrossResets: true });
    history({ limit: 10, messageId: "a4" });
    history({ limit: 10, messageId: "a1" });
    history({ limit: 10, messageId: "a1", acrossResets: true });
    history({ limit: 10, author: "assistant", acrossResets: true });
    history({ limit: 10, outgoing: true });
    history({ limit: 10, before: "missing" });
    history({ limit: 10 }, "bg", "th1");
    history({ limit: 10 }, "ag", "th2");
    recorder.call("db:threads.history.turnTrace", { threadId: "th1", turnId: "t1" }, () =>
      database.readTurnTrace("th1", "t1"),
    );
    return { name: "thread-misc", steps: recorder.steps };
  } finally {
    vi.useRealTimers();
    close();
  }
}

async function build(): Promise<Scenario[]> {
  return [
    await memoryScenario(),
    await rosterScenario(),
    await usageScenario(),
    await memoryWritesScenario(),
    await threadsScenario(),
    await threadMessagesScenario(),
    await threadMiscScenario(),
  ];
}

describe("slice fixtures for the Rust database layer", () => {
  it("are current (or are written with CODEBOT_DB_WRITE_SLICE_FIXTURES=1)", async () => {
    const scenarios = await build();
    // The memory scenario really exercises paging and the byte budget.
    const pages = scenarios[0]?.steps.filter((step) => step.kind === "call" && step.method === "db:memory.listPage");
    expect(pages?.length).toBeGreaterThan(3);
    const text = `${JSON.stringify(scenarios, null, 1)}\n`;
    if (process.env.CODEBOT_DB_WRITE_SLICE_FIXTURES === "1") {
      writeFileSync(FIXTURES, text);
      return;
    }
    expect(JSON.parse(readFileSync(FIXTURES, "utf8"))).toEqual(JSON.parse(text));
  });
});
