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
import { CONVERSATION_UPDATED } from "../../backend/database/conversation-writer";
import { recordDeletedThreadHistory, recordDeletedThreadMessage } from "../../backend/database/deleted-thread-messages";
import { storagePlacementPage, storageThreadSize, storageThreads } from "../../backend/database/storage-usage-queries";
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
  thread_event_compaction:
    "SELECT thread_id, through_sequence, compacted_at FROM thread_event_compaction ORDER BY thread_id",
  projection_provider_sessions:
    "SELECT id, thread_id, provider, external_session_id, model, effort, state, created_at, updated_at, resume_cursor, last_event_sequence FROM projection_provider_sessions ORDER BY id",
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
        {
          detail: {},
          snapshot: { agentId: "ag", threadId: "th1", activeTurnId: null, revision: 3, messages: [m("m1"), m("m3")] },
        },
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
    recorder.callEffect(
      "db:threads.recordDeletedMessage",
      { threadId: "th1", messageId: "m3", deletedAt: at("15:00:00") },
      () => recordDeletedThreadMessage(database.connection, "th1", "m3", at("15:00:00")),
    );
    recorder.dump({
      projection_deleted_thread_messages: THREAD_MESSAGE_TABLES.projection_deleted_thread_messages,
      projection_pinned_thread_messages: THREAD_MESSAGE_TABLES.projection_pinned_thread_messages,
      projection_thread_reads: THREAD_MESSAGE_TABLES.projection_thread_reads,
      projection_thread_read_baselines: THREAD_MESSAGE_TABLES.projection_thread_read_baselines,
      orchestration_events: THREAD_MESSAGE_TABLES.orchestration_events,
    });
    recorder.callEffect(
      "db:threads.recordDeletedMessage",
      { threadId: "th1", messageId: "m6", deletedAt: at("15:01:00") },
      () => recordDeletedThreadMessage(database.connection, "th1", "m6", at("15:01:00")),
    );
    recorder.callEffect("db:threads.recordDeletedHistory", { threadId: "th1", deletedAt: at("15:02:00") }, () =>
      recordDeletedThreadHistory(database.connection, "th1", at("15:02:00")),
    );
    recorder.dump(THREAD_MESSAGE_TABLES);
    recorder.call("db:threads.deletedIds", { threadId: "th1" }, () => [
      ...database.deletedConversationMessageIds("th1"),
    ]);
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

const WRITER_TABLES = {
  projection_threads:
    "SELECT thread_id, agent_id, title, active_turn_id, last_event_sequence FROM projection_threads ORDER BY thread_id",
  projection_thread_messages:
    "SELECT thread_id, message_id, turn_id, author, status, item_type, created_at, ordinal, message_json, last_event_sequence, group_start, group_first, group_id, turn_rank FROM projection_thread_messages ORDER BY thread_id, message_id",
  projection_turns:
    "SELECT turn_id, thread_id, provider_session_id, status, started_at, completed_at, last_event_sequence FROM projection_turns ORDER BY turn_id",
  projection_thread_activities:
    "SELECT activity_id, thread_id, turn_id, activity_type, payload_json, created_at, last_event_sequence FROM projection_thread_activities ORDER BY activity_id",
  projection_attachments:
    "SELECT attachment_id, owner_kind, owner_id, name, metadata_json, created_at, last_event_sequence FROM projection_attachments ORDER BY attachment_id",
  agent_usage_activity:
    "SELECT agent_id, activity_id, turn_id, provider, model, kind, occurred_at FROM agent_usage_activity ORDER BY agent_id, activity_id",
  projection_deleted_thread_messages:
    "SELECT thread_id, message_id, deleted_at FROM projection_deleted_thread_messages ORDER BY thread_id, message_id",
  projection_thread_summaries:
    "SELECT summary_id, thread_id, through_message_id, summary_text, estimated_tokens, created_at, last_event_sequence FROM projection_thread_summaries ORDER BY summary_id",
  orchestration_events:
    "SELECT sequence, command_id, aggregate_type, aggregate_id, event_type, CASE WHEN aggregate_type = 'thread' THEN occurred_at END AS occurred_at, payload_json FROM orchestration_events ORDER BY sequence",
  orchestration_command_receipts:
    "SELECT command_id, first_sequence, last_sequence, result_json FROM orchestration_command_receipts ORDER BY command_id",
};

async function writerScenario(): Promise<Scenario> {
  const { database, close } = await open();
  vi.useFakeTimers({ toFake: ["Date"] });
  try {
    const recorder = new Recorder(database);
    const at = (time: string) => `2026-09-01T${time}.000Z`;
    const tick = (time: string) => {
      vi.setSystemTime(new Date(at(time)));
      return at(time);
    };
    const a1 = agent("a1", "Alpha", { provider: "claude", model: "claude-sonnet-5-5", threadId: "th1" });
    const a2 = agent("a2", "Beta", { provider: "codex", model: "gpt-5", threadId: "th2" });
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
    const newest = () => {
      const activity = database.connection
        .prepare("SELECT activity_id FROM projection_thread_activities ORDER BY rowid DESC LIMIT 1")
        .get() as { activity_id: string } | undefined;
      const command = database.connection
        .prepare("SELECT command_id FROM orchestration_events ORDER BY sequence DESC LIMIT 1")
        .get() as { command_id: string } | undefined;
      return { activityId: activity?.activity_id ?? "", commandId: command?.command_id ?? "" };
    };
    const message = (id: string, author: string, time: string, extra: Record<string, unknown> = {}) => ({
      id,
      text: `text of ${id}`,
      createdAt: at(time),
      author,
      status: "completed",
      ...extra,
    });
    const file = (id: string) => ({
      id,
      name: `${id}.txt`,
      size: 3,
      kind: "file",
      mimeType: "text/plain",
      previewKind: "text",
      previewUrl: null,
    });
    const snapshot = (
      agentId: string,
      threadId: string,
      activeTurnId: string | null,
      messages: unknown[],
      revision = 0,
    ) => ({
      agentId,
      threadId,
      activeTurnId,
      revision,
      messages,
    });
    /** Runs a TS write and records the Rust call with the ids and time TS made. */
    const record = <T>(method: string, now: string, params: Record<string, unknown>, run: () => T, ids = true) => {
      let result: unknown;
      try {
        result = json(run());
      } catch (error) {
        result = { error: error instanceof Error ? error.message : String(error) };
      }
      recorder.steps.push({
        kind: "call",
        method,
        params: ids ? { ...newest(), ...params, now } : { ...params, now },
        result,
      });
      return result;
    };
    const dump = () => recorder.dump(WRITER_TABLES);

    // persistConversation: first snapshot, then a completed turn with a removed message.
    let now = tick("10:00:00");
    const turn1 = [
      message("u1", "user", "10:00:00", { turnId: "t1", attachments: [file("f1")] }),
      message("c1", "assistant", "10:00:05", { turnId: "t1", itemType: "commentary" }),
      message("r1", "assistant", "10:00:09", { turnId: "t1", status: "streaming" }),
    ];
    const first = snapshot("a1", "th1", "t1", turn1);
    record(
      "db:threads.writer.persistConversation",
      now,
      { snapshot: first, eventType: "turn.started", payload: { turnId: "t1" }, commandId: "conv:1" },
      () => database.persistConversation(first as never, "turn.started", { turnId: "t1" }, "conv:1"),
    );
    dump();
    now = tick("10:01:00");
    const second = snapshot("a1", "th1", null, [
      turn1[0],
      message("r1", "assistant", "10:00:09", { turnId: "t1", text: "done" }),
      message("a9", "assistant", "10:00:30", { turnId: "t1", itemType: "final_answer" }),
    ]);
    record(
      "db:threads.writer.persistConversation",
      now,
      {
        snapshot: second,
        eventType: "turn.completed",
        payload: { turnId: "t1", status: "completed" },
        commandId: "conv:2",
      },
      () =>
        database.persistConversation(
          second as never,
          "turn.completed",
          { turnId: "t1", status: "completed" },
          "conv:2",
        ),
    );
    // Replaying a command id returns the stored revision and changes nothing.
    record(
      "db:threads.writer.persistConversation",
      now,
      {
        snapshot: second,
        eventType: "turn.completed",
        payload: { turnId: "t1", status: "completed" },
        commandId: "conv:2",
      },
      () =>
        database.persistConversation(
          second as never,
          "turn.completed",
          { turnId: "t1", status: "completed" },
          "conv:2",
        ),
    );
    // No thread: returned unchanged. Unknown agent: error.
    const none = snapshot("a1", null as never, null, []);
    record(
      "db:threads.writer.persistConversation",
      now,
      { snapshot: none, eventType: "x", payload: {}, commandId: "n" },
      () => database.persistConversation(none as never, "x", {}, "n"),
    );
    const stranger = snapshot("ghost", "th1", null, [message("g1", "user", "10:01:30")]);
    record(
      "db:threads.writer.persistConversation",
      now,
      { snapshot: stranger, eventType: "x", payload: {}, commandId: "ghost:1" },
      () => database.persistConversation(stranger as never, "x", {}, "ghost:1"),
      false,
    );
    dump();

    // appendConversationMessage.
    now = tick("10:02:00");
    const appended = message("u2", "user", "10:02:00", { turnId: "t2", attachments: [file("f2"), file("f3")] });
    record(
      "db:threads.writer.appendMessage",
      now,
      {
        agentId: "a1",
        threadId: "th1",
        activeTurnId: "t2",
        message: appended,
        eventType: "message.appended",
        detail: { why: 1 },
        commandId: "app:1",
      },
      () =>
        database.appendConversationMessage({
          agentId: "a1",
          threadId: "th1",
          activeTurnId: "t2",
          message: appended as never,
          eventType: "message.appended",
          detail: { why: 1 },
          commandId: "app:1",
        }),
    );
    record(
      "db:threads.writer.appendMessage",
      now,
      {
        agentId: "a2",
        threadId: "th1",
        activeTurnId: null,
        message: appended,
        eventType: "message.appended",
        commandId: "app:2",
      },
      () =>
        database.appendConversationMessage({
          agentId: "a2",
          threadId: "th1",
          activeTurnId: null,
          message: appended as never,
          eventType: "message.appended",
          commandId: "app:2",
        }),
      false,
    );
    dump();

    // Streaming: the same message several times (older streamed events are superseded), a key change, a batch.
    const stream = (text: string, time: string, extra: Record<string, unknown> = {}) => {
      now = tick(time);
      const input = {
        snapshot: snapshot("a1", "th1", "t2", [
          appended,
          message("s1", "assistant", "10:02:10", { turnId: "t2", status: "streaming", text, ...extra }),
        ]),
        messageId: "s1",
        eventType: "message.streamed",
        detail: { text },
      };
      record("db:threads.writer.persistStreamingMessage", now, { ...input }, () =>
        database.persistStreamingMessage(input as never),
      );
    };
    stream("a", "10:02:11");
    stream("ab", "10:02:12");
    stream("abc", "10:02:13");
    stream("abcd", "10:02:14", { itemType: "commentary" });
    stream("abcde", "10:02:15", { itemType: "commentary", status: "completed" });
    const missing = {
      snapshot: snapshot("a1", "th1", "t2", [appended]),
      messageId: "absent",
      eventType: "message.streamed",
    };
    record("db:threads.writer.persistStreamingMessage", now, { ...missing }, () =>
      database.persistStreamingMessage(missing as never),
    );
    now = tick("10:02:20");
    const batch = [
      {
        snapshot: snapshot("a1", "th1", "t2", [
          message("s2", "assistant", "10:02:18", { turnId: "t2", status: "streaming" }),
        ]),
        messageId: "s2",
        eventType: "message.streamed",
      },
      {
        snapshot: snapshot("ghost", "th1", "t2", [message("s3", "assistant", "10:02:19", { turnId: "t2" })]),
        messageId: "s3",
        eventType: "message.streamed",
      },
    ];
    recorder.steps.push({
      kind: "call",
      method: "db:threads.writer.persistStreamingMessages",
      params: { inputs: batch.map((input, index) => ({ ...input, now, commandId: `batch:${index}` })) },
      result: json(
        database
          .persistStreamingMessages(batch.map((input, index) => ({ ...input, commandId: `batch:${index}` })) as never)
          .map((entry) => ("error" in entry ? { error: (entry.error as Error).message } : entry)),
      ),
    });
    dump();

    // persistConversationChanges: generated command ids supersede each other; deletions and removals.
    const change = (extra: Record<string, unknown>, ids = true) => {
      const input = {
        agentId: "a1",
        threadId: "th1",
        activeTurnId: "t2",
        eventType: CONVERSATION_UPDATED,
        changedMessages: [] as unknown[],
        ...extra,
      };
      const result = record(
        "db:threads.writer.persistChanges",
        now,
        { ...input, commandIdGiven: "commandId" in input },
        () => database.persistConversationChanges(input as never),
        ids,
      );
      return result;
    };
    now = tick("10:03:00");
    change({ changedMessages: [message("s1", "assistant", "10:02:10", { turnId: "t2", text: "edited" })] });
    now = tick("10:03:01");
    change({
      changedMessages: [
        message("s1", "assistant", "10:02:10", { turnId: "t2", text: "edited again" }),
        message("n1", "assistant", "10:03:01", { turnId: "t2", attachments: [file("f9")] }),
      ],
    });
    now = tick("10:03:02");
    change({ changedMessages: [message("n2", "user", "10:03:02", { turnId: "t3" })], activeTurnId: "t3" });
    now = tick("10:03:03");
    change({
      eventType: "message.edited",
      changedMessages: [message("n1", "assistant", "10:03:01", { turnId: "t2", text: "edited by hand" })],
      removedMessageIds: ["u2"],
      detail: { by: "user" },
      commandId: "chg:1",
    });
    now = tick("10:03:04");
    change({
      eventType: "message.deleted",
      changedMessages: [message("n2", "user", "10:03:02", { turnId: "t3", text: "deleted soon" })],
      deletedMessageIds: ["n2"],
      commandId: "chg:2",
    });
    now = tick("10:03:05");
    change({
      eventType: "turn.completed",
      activeTurnId: null,
      detail: { turnId: "t3", status: "failed" },
      commandId: "chg:3",
    });
    now = tick("10:03:06");
    change({
      eventType: "turn.interrupted-by-restart",
      activeTurnId: "t4",
      detail: { turnId: "t2" },
      commandId: "chg:4",
    });
    change({ agentId: "a2", eventType: "x", commandId: "chg:5" }, false);
    dump();
    for (const messages of [
      [message("n1", "assistant", "10:03:01", { turnId: "t2", text: "edited by hand" })],
      [message("n1", "assistant", "10:03:01", { turnId: "t2", text: "different" }), message("z9", "user", "10:04:00")],
      [message("n2", "user", "10:03:02", { turnId: "t3" })],
      [],
    ])
      recorder.call("db:threads.writer.changedMessages", { threadId: "th1", messages }, () =>
        database.changedConversationMessages("th1", messages as never),
      );

    // upsertProviderHistoryMessage: new, merged, unchanged, with activeTurnId, deleted, wrong thread.
    const imported = (extra: Record<string, unknown> = {}) =>
      message("p1", "assistant", "10:05:00", { turnId: "t5", text: "imported", ...extra });
    const upsert = (input: Record<string, unknown>, time: string, ids = true) => {
      now = tick(time);
      return record(
        "db:threads.writer.upsertProviderHistory",
        now,
        input,
        () => database.upsertProviderHistoryMessage(input as never),
        ids,
      );
    };
    upsert({ agentId: "a1", threadId: "th1", message: imported(), commandId: "ph:1" }, "10:05:00");
    upsert(
      { agentId: "a1", threadId: "th1", message: imported({ attachments: [file("f5")] }), commandId: "ph:2" },
      "10:05:01",
    );
    upsert(
      { agentId: "a1", threadId: "th1", message: imported({ attachments: [file("f5")] }), commandId: "ph:3" },
      "10:05:02",
    );
    upsert(
      { agentId: "a1", threadId: "th1", activeTurnId: "t5", message: imported({ text: "again" }), commandId: "ph:4" },
      "10:05:03",
    );
    upsert(
      { agentId: "a1", threadId: "th1", activeTurnId: null, message: imported({ text: "last" }), commandId: "ph:5" },
      "10:05:04",
    );
    upsert({ agentId: "a2", threadId: "th1", message: imported(), commandId: "ph:6" }, "10:05:05", false);
    upsert(
      {
        agentId: "a2",
        threadId: "th2",
        message: message("q1", "user", "10:06:00", { turnId: "t6" }),
        commandId: "ph:7",
      },
      "10:06:00",
    );
    upsert(
      { agentId: "a2", threadId: "thX", message: message("q2", "user", "10:06:01"), commandId: "ph:8" },
      "10:06:01",
      false,
    );
    upsert(
      { agentId: "a1", threadId: "th1", message: message("n2", "user", "10:03:02"), commandId: "ph:9" },
      "10:06:02",
      false,
    );
    dump();

    // deleteThreadHistory: summaries and their events disappear with the messages.
    now = tick("10:07:00");
    const saved = database.saveThreadSummary("th2", "q1", "Summary of th2", 12);
    recorder.steps.push({
      kind: "call",
      method: "db:threads.saveSummary",
      params: { ...saved, payloadJson: JSON.stringify(saved) },
      result: json(saved),
    });
    now = tick("10:07:30");
    record("db:threads.writer.deleteHistory", now, { agentId: "a2", threadId: "th2" }, () =>
      database.deleteThreadHistory({ agentId: "a2", threadId: "th2" }),
    );
    dump();

    // Replay and compaction: sessions, a summary, repeated updates written like old generated ones.
    now = tick("11:00:00");
    const session = database.bindProviderSession({
      threadId: "th1",
      provider: "claude",
      externalSessionId: "ext-r1",
      model: "m-1",
      effort: "high",
    });
    recorder.steps.push({
      kind: "call",
      method: "db:threads.sessions.bind",
      params: { session, payloadJson: JSON.stringify(session) },
      result: json(session),
    });
    now = tick("11:01:00");
    const kept = database.saveThreadSummary("th1", "u1", "Summary of th1", 7);
    recorder.steps.push({
      kind: "call",
      method: "db:threads.saveSummary",
      params: { ...kept, payloadJson: JSON.stringify(kept) },
      result: json(kept),
    });
    const generated = (n: number) =>
      `conversation:${CONVERSATION_UPDATED}:00000000-0000-4000-8000-${String(n).padStart(12, "0")}`;
    const manualChange = (n: number, extra: Record<string, unknown>) => {
      now = tick(`11:02:${String(n).padStart(2, "0")}`);
      change({ commandId: `manual:${n}`, activeTurnId: "t3", ...extra });
      recorder.sql("UPDATE orchestration_events SET command_id = ? WHERE command_id = ?", generated(n), `manual:${n}`);
      recorder.sql(
        "UPDATE orchestration_command_receipts SET command_id = ? WHERE command_id = ?",
        generated(n),
        `manual:${n}`,
      );
    };
    manualChange(1, { changedMessages: [message("s1", "assistant", "10:02:10", { turnId: "t2", text: "r1" })] });
    manualChange(2, { changedMessages: [message("s1", "assistant", "10:02:10", { turnId: "t2", text: "r2" })] });
    manualChange(3, {
      changedMessages: [
        message("s1", "assistant", "10:02:10", { turnId: "t2", text: "r2" }),
        message("n9", "assistant", "11:02:03", { turnId: "t3", text: "new" }),
      ],
    });
    manualChange(4, { changedMessages: [message("n9", "assistant", "11:02:03", { turnId: "t3", text: "newer" })] });
    manualChange(5, {
      changedMessages: [message("n9", "assistant", "11:02:03", { turnId: "t3", text: "newer" })],
    });
    dump();
    now = tick("11:05:00");
    const eventCount = (
      database.connection
        .prepare("SELECT count(*) AS n FROM orchestration_events WHERE aggregate_type = 'thread' AND aggregate_id = 'th1'")
        .get() as { n: number }
    ).n;
    const rebuilt = json(database.rebuildThreadProjection("th1"));
    const rebuiltIds = (
      database.connection
        .prepare("SELECT activity_id FROM projection_thread_activities WHERE thread_id = 'th1' ORDER BY rowid")
        .all() as { activity_id: string }[]
    ).map((row) => row.activity_id);
    expect(rebuiltIds).toHaveLength(eventCount);
    recorder.steps.push({
      kind: "call",
      method: "db:threads.replay.rebuild",
      params: { threadId: "th1", now, activityIds: rebuiltIds },
      result: rebuilt,
    });
    recorder.call("db:threads.replay.rebuild", { threadId: "ghost", now, activityIds: [] }, () =>
      database.rebuildThreadProjection("ghost"),
    );
    dump();
    for (let round = 0; round < 12; round += 1) {
      now = tick(`11:10:${String(round).padStart(2, "0")}`);
      const batch = database.compactThreadEvents();
      recorder.steps.push({
        kind: "call",
        method: "db:threads.replay.compactNext",
        params: { now },
        result: json(batch),
      });
      dump();
      if (batch.done) break;
    }
    return { name: "writer", steps: recorder.steps };
  } finally {
    vi.useRealTimers();
    close();
  }
}

async function queriesScenario(): Promise<Scenario> {
  const { database, close } = await open();
  vi.useFakeTimers({ toFake: ["Date"] });
  try {
    const recorder = new Recorder(database);
    const at = (time: string) => `2026-09-02T${time}.000Z`;
    const tick = (time: string) => {
      vi.setSystemTime(new Date(at(time)));
      return at(time);
    };
    const a1 = agent("a1", "Alpha", { provider: "claude", model: "claude-sonnet-5-5", threadId: "th1" });
    const a2 = agent("a2", "Beta", { provider: "codex", model: "gpt-5", threadId: "th2" });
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
    const message = (id: string, author: string, time: string, extra: Record<string, unknown> = {}) => ({
      id,
      text: `text of ${id}`,
      createdAt: at(time),
      author,
      status: "completed",
      ...extra,
    });
    const file = (id: string, name: string) => ({
      id,
      name,
      size: 3,
      kind: "file",
      mimeType: "text/plain",
      previewKind: "text",
      previewUrl: null,
    });
    let commands = 0;
    const persist = (agentId: string, threadId: string, active: string | null, messages: unknown[], time: string) => {
      const now = tick(time);
      commands += 1;
      const commandId = `conv:${commands}`;
      const snapshot = { agentId, threadId, activeTurnId: active, revision: 0, messages };
      const activity = database.connection
        .prepare("SELECT activity_id FROM projection_thread_activities ORDER BY rowid DESC LIMIT 1")
        .get() as { activity_id: string } | undefined;
      void activity;
      const result = json(database.persistConversation(snapshot as never, "turn.updated", { turnId: active }, commandId));
      const newestActivity = database.connection
        .prepare("SELECT activity_id FROM projection_thread_activities ORDER BY rowid DESC LIMIT 1")
        .get() as { activity_id: string } | undefined;
      recorder.steps.push({
        kind: "call",
        method: "db:threads.writer.persistConversation",
        params: {
          activityId: newestActivity?.activity_id ?? "",
          commandId,
          snapshot,
          eventType: "turn.updated",
          payload: { turnId: active },
          now,
        },
        result,
      });
    };
    const q = (method: string, params: Record<string, unknown>, run: () => unknown) =>
      recorder.call(`db:threads.queries.${method}`, params, run);

    // Thread th1: three turns, a steered second user message, markers, a reply reference, files.
    persist(
      "a1",
      "th1",
      "t1",
      [
        message("u1", "user", "09:00:00", { turnId: "t1", attachments: [file("f1", "Report  Final.txt")] }),
        message("c1", "assistant", "09:00:05", { turnId: "t1", itemType: "commentary" }),
        message("r1", "assistant", "09:00:09", { turnId: "t1", text: "Hello World from the agent" }),
        message("w0", "assistant", "08:59:00", { itemType: "agent_welcome" }),
      ],
      "09:00:10",
    );
    persist(
      "a1",
      "th1",
      "t2",
      [
        message("u1", "user", "09:00:00", { turnId: "t1", attachments: [file("f1", "Report  Final.txt")] }),
        message("c1", "assistant", "09:00:05", { turnId: "t1", itemType: "commentary" }),
        message("r1", "assistant", "09:00:09", { turnId: "t1", text: "Hello World from the agent" }),
        message("w0", "assistant", "08:59:00", { itemType: "agent_welcome" }),
        message("u2", "user", "09:10:00", { turnId: "t2", text: "hello   world 100%_done" }),
        message("r2", "assistant", "09:10:20", { turnId: "t2", text: "\u4f60\u597d\u4e16\u754c and \u00c4PFEL", replyToMessageId: "u1" }),
        message("u3", "user", "09:10:40", { turnId: "t2", steered: true, text: "steer it" }),
        message("r3", "assistant", "09:10:50", { turnId: "t2", status: "streaming", text: "partial" }),
        message("e1", "assistant", "09:11:00", { itemType: "routine-event:a", text: "hello routine" }),
        message("e2", "assistant", "09:11:10", { itemType: "setting-link:b" }),
        message("e3", "assistant", "09:11:20", { itemType: "hosted-site-event:c" }),
        message("e4", "assistant", "09:11:30", { itemType: "routine_quiet_answer", text: "hello quiet" }),
        message("e5", "assistant", "09:11:40", { itemType: "routine-run-event:d" }),
        message("u4", "user", "09:20:00", { turnId: "t3", attachments: [file("f2", "photo_01.png"), file("f3", "notes.txt")] }),
        message("r4", "assistant", "09:20:30", { turnId: "t3", itemType: "final_answer", text: "visual", }),
        message("l1", "assistant", "09:21:00", { text: "no turn message" }),
      ],
      "09:21:10",
    );
    persist("a2", "th2", "t9", [message("x1", "user", "09:30:00", { turnId: "t9", text: "Hello from Beta" })], "09:30:10");
    for (const side of ["th3", "th4"]) {
      recorder.sql(
        "INSERT INTO projection_threads (thread_id, agent_id, title, active_turn_id, created_at, updated_at, last_event_sequence) VALUES (?, 'a1', 'T', NULL, ?, ?, 0)",
        side,
        at("09:39:00"),
        at("09:39:00"),
      );
    }
    persist("a1", "th3", "t7", [message("s1", "user", "09:40:00", { turnId: "t7", text: "side thread hello" })], "09:40:10");
    persist("a1", "th4", "t8", [message("s2", "user", "09:41:00", { turnId: "t8", text: "archived side hello" })], "09:41:10");
    recorder.sql(
      "INSERT INTO projection_agent_threads (thread_id, agent_id, legacy_task_id, origin, title, title_source, created_at, updated_at, archived_at, last_event_sequence) VALUES (?, ?, ?, 'user', 'Side', 'auto', ?, ?, ?, 0)",
      "th3", "a1", "task-3", at("09:40:00"), at("09:40:00"), null,
    );
    recorder.sql(
      "INSERT INTO projection_agent_threads (thread_id, agent_id, legacy_task_id, origin, title, title_source, created_at, updated_at, archived_at, last_event_sequence) VALUES (?, ?, ?, 'user', 'Old', 'auto', ?, ?, ?, 0)",
      "th4", "a1", "task-4", at("09:41:00"), at("09:41:00"), at("09:50:00"),
    );
    recorder.sql(
      "INSERT OR REPLACE INTO projection_turns (turn_id, thread_id, status, started_at, last_event_sequence) VALUES (?, ?, 'running', ?, 5)",
      "t2", "th1", at("09:10:00"),
    );
    recorder.sql(
      "INSERT OR REPLACE INTO projection_turns (turn_id, thread_id, status, started_at, last_event_sequence) VALUES (?, ?, 'completed', ?, 3)",
      "t1", "th1", at("09:00:00"),
    );

    q("read", { agentId: "a1", threadId: "th1" }, () => database.readConversation("a1", "th1"));
    q("read", { agentId: "a1", threadId: null }, () => database.readConversation("a1", null));
    q("read", { agentId: "a2", threadId: "th1" }, () => database.readConversation("a2", "th1"));
    q("readTurn", { agentId: "a1", threadId: "th1", turnId: "t2" }, () => database.readTurnConversation("a1", "th1", "t2"));
    q("latestTurnId", { turnIds: ["t1", "t2", "zz"] }, () => database.readLatestTurnId(["t1", "t2", "zz"]));
    q("latestTurnId", { turnIds: [] }, () => database.readLatestTurnId([]));
    q("turnAssistantMessages", { agentId: "a1", turnId: "t2" }, () => database.readTurnAssistantMessages("a1", "t2"));
    q("activeTurnId", { agentId: "a1", threadId: "th1" }, () => database.readActiveTurnId("a1", "th1"));
    q("activeTurnId", { agentId: "a1", threadId: "nope" }, () => database.readActiveTurnId("a1", "nope"));
    q("runningTurnIds", {}, () => Object.fromEntries(database.readRunningTurnIds()));
    q("sentMessageStats", {}, () => database.readSentMessageStats());
    q("revision", { agentId: "a1", threadId: "th1" }, () => database.readConversationRevision("a1", "th1"));
    q("revision", { agentId: "a1", threadId: null }, () => database.readConversationRevision("a1", null));
    q("runtime", { agentId: "a1", threadId: "th1" }, () => database.readConversationRuntime("a1", "th1"));
    q("runtime", { agentId: "a1", threadId: "nope" }, () => database.readConversationRuntime("a1", "nope"));
    q("messages", { agentId: "a1", threadId: "th1", messageIds: ["u1", "r2", "zz"] }, () =>
      database.readConversationMessages("a1", "th1", ["u1", "r2", "zz"]),
    );
    q("messagesOfItemType", { agentId: "a1", threadId: "th1", itemType: "final_answer" }, () =>
      database.readConversationMessagesOfItemType("a1", "th1", "final_answer"),
    );
    q("recoveryMessages", { agentId: "a1", threadId: "th1", activeTurnId: "t2" }, () =>
      database.readConversationRecoveryMessages("a1", "th1", "t2"),
    );
    q("recoveryMessages", { agentId: "a1", threadId: "th1", activeTurnId: null }, () =>
      database.readConversationRecoveryMessages("a1", "th1", null),
    );

    const exclusionSets = [
      {},
      { excludeRoutineEvents: true, excludeRoutineRunEvents: true, excludeHostedSiteEvents: true, excludeRoutineQuietAnswers: true, excludeSettingLinks: true },
      { excludeSettingLinks: true },
    ];
    for (const exclusions of exclusionSets) {
      for (const limit of [1, 3, 5, 500]) {
        const page = (anchor: unknown) =>
          q("page", { agentId: "a1", threadId: "th1", anchor, limit, exclusions }, () =>
            database.readConversationPage("a1", "th1", anchor as never, limit, exclusions),
          ) as { pageInfo?: { olderCursor?: string | null } };
        const latest = page({ type: "latest" });
        let cursor = latest.pageInfo?.olderCursor ?? null;
        for (let depth = 0; cursor && depth < 6; depth += 1) {
          const next = page({ type: "before", cursor });
          cursor = next.pageInfo?.olderCursor ?? null;
        }
        page({ type: "around", messageId: "r2" });
        page({ type: "around", messageId: "missing" });
      }
    }
    q("page", { agentId: "a1", threadId: null, anchor: { type: "latest" }, limit: 5, exclusions: {} }, () =>
      database.readConversationPage("a1", null, { type: "latest" }, 5, {}),
    );
    q("page", { agentId: "a1", threadId: "th1", anchor: { type: "latest" }, limit: 0, exclusions: {} }, () =>
      database.readConversationPage("a1", "th1", { type: "latest" }, 0, {}),
    );
    q("page", { agentId: "a1", threadId: "th1", anchor: { type: "before", cursor: "!!" }, limit: 3, exclusions: {} }, () =>
      database.readConversationPage("a1", "th1", { type: "before", cursor: "!!" }, 3, {}),
    );
    const v1 = Buffer.from(
      JSON.stringify({ version: 1, createdAt: at("09:10:20"), ordinal: 0, messageId: "r2" }),
      "utf8",
    ).toString("base64url");
    q("page", { agentId: "a1", threadId: "th1", anchor: { type: "before", cursor: v1 }, limit: 4, exclusions: {} }, () =>
      database.readConversationPage("a1", "th1", { type: "before", cursor: v1 }, 4, {}),
    );
    const v1Missing = Buffer.from(
      JSON.stringify({ version: 1, createdAt: at("09:10:20"), ordinal: 4, messageId: "gone" }),
      "utf8",
    ).toString("base64url");
    q("page", { agentId: "a1", threadId: "th1", anchor: { type: "before", cursor: v1Missing }, limit: 4, exclusions: {} }, () =>
      database.readConversationPage("a1", "th1", { type: "before", cursor: v1Missing }, 4, {}),
    );

    for (const id of ["u1", "r2", "l1", "w0", "missing"]) {
      q("cursorAt", { threadId: "th1", messageId: id }, () => database.conversationCursorAt("th1", id));
      q("countBefore", { threadId: "th1", messageId: id, exclusions: {} }, () => database.conversationCountBefore("th1", id));
      q("countBefore", { threadId: "th1", messageId: id, exclusions: exclusionSets[1] }, () =>
        database.conversationCountBefore("th1", id, exclusionSets[1]),
      );
      q("hasAfter", { threadId: "th1", messageId: id, exclusions: {} }, () => database.conversationHasAfter("th1", id));
      q("hasAfter", { threadId: "th1", messageId: id, exclusions: exclusionSets[1] }, () =>
        database.conversationHasAfter("th1", id, exclusionSets[1]),
      );
      q("supportedCursor", { threadId: "th1", through: id, exclusions: exclusionSets[1] }, () =>
        database.supportedConversationCursor("th1", id, exclusionSets[1]),
      );
    }
    q("supportedCursor", { threadId: "th1", through: null, exclusions: {} }, () =>
      database.supportedConversationCursor("th1", null),
    );

    const searches: [string, string | undefined, string | undefined, number, boolean][] = [
      ["hello", undefined, undefined, 2, false],
      ["hello", undefined, undefined, 2, true],
      ["HELLO world", undefined, undefined, 10, false],
      ["hello   world", "a1", undefined, 10, false],
      ["100%_", undefined, undefined, 10, false],
      ["%", undefined, undefined, 10, false],
      ["\u4f60\u597d", undefined, undefined, 10, false],
      ["\u00e4pfel", undefined, undefined, 10, false],
      ["\u00c4PFEL", undefined, undefined, 10, false],
      ["   ", undefined, undefined, 10, false],
      ["text of", "a2", undefined, 10, false],
      ["routine", undefined, undefined, 10, false],
      ["quiet", undefined, undefined, 10, false],
    ];
    for (const [query, agentId, cursor, limit, side] of searches) {
      const params = { query, agentId: agentId ?? null, cursor: cursor ?? null, limit, includeSideThreads: side };
      const first = q("searchMessages", params, () =>
        database.searchConversationMessages(query, agentId, cursor, limit, side),
      ) as { nextCursor?: string | null };
      if (first.nextCursor) {
        const next = first.nextCursor;
        q("searchMessages", { ...params, cursor: next }, () =>
          database.searchConversationMessages(query, agentId, next, limit, side),
        );
      }
    }
    q("searchMessages", { query: "hello", agentId: null, cursor: "bad", limit: 2, includeSideThreads: false }, () =>
      database.searchConversationMessages("hello", undefined, "bad", 2, false),
    );
    q("searchMessages", { query: "hello", agentId: null, cursor: null, limit: 0, includeSideThreads: false }, () =>
      database.searchConversationMessages("hello", undefined, undefined, 0, false),
    );
    for (const [query, limit] of [["", 2], ["report final", 5], ["PHOTO_", 5], ["txt", 1], ["%", 5]] as const) {
      const first = q("searchFiles", { query, cursor: null, limit }, () =>
        database.searchConversationFiles(query, undefined, limit),
      ) as { nextCursor?: string | null };
      if (first.nextCursor) {
        const next = first.nextCursor;
        q("searchFiles", { query, cursor: next, limit }, () => database.searchConversationFiles(query, next, limit));
      }
    }
    return { name: "queries", steps: recorder.steps };
  } finally {
    vi.useRealTimers();
    close();
  }
}

const MAILBOX_TABLES = {
  projection_mailbox_messages:
    "SELECT message_id, sender_kind, sender_agent_id, text, reply_to_message_id, created_at, message_json, last_event_sequence FROM projection_mailbox_messages ORDER BY message_id",
  projection_deliveries:
    "SELECT delivery_id, message_id, recipient_agent_id, status, turn_id, error, created_at, delivery_json, last_event_sequence FROM projection_deliveries ORDER BY delivery_id",
  projection_reactions:
    "SELECT agent_id, message_id, actor_kind, actor_agent_id, emoji, updated_at, last_event_sequence FROM projection_reactions ORDER BY agent_id, message_id, actor_kind, actor_agent_id",
  projection_queue_state:
    "SELECT agent_id, paused, metadata_json, last_event_sequence FROM projection_queue_state ORDER BY agent_id",
  projection_attachments:
    "SELECT attachment_id, owner_kind, owner_id, name, path, metadata_json, created_at, last_event_sequence FROM projection_attachments ORDER BY attachment_id",
  file_deletion_outbox:
    "SELECT id, path, reason, created_at, attempts, last_error FROM file_deletion_outbox ORDER BY id",
  orchestration_events:
    "SELECT sequence, command_id, aggregate_type, aggregate_id, event_type, payload_json FROM orchestration_events ORDER BY sequence",
  orchestration_command_receipts:
    "SELECT command_id, first_sequence, last_sequence, result_json FROM orchestration_command_receipts ORDER BY command_id",
};

async function mailboxScenario(): Promise<Scenario> {
  const { database, close } = await open();
  vi.useFakeTimers({ toFake: ["Date"] });
  try {
    const recorder = new Recorder(database);
    const at = (time: string) => `2026-09-03T${time}.000Z`;
    const tick = (time: string) => {
      vi.setSystemTime(new Date(at(time)));
      return at(time);
    };
    const attachment = (id: string) => ({ id, name: `${id}.txt`, path: `/files/${id}.txt` });
    const message = (id: string, extra: Record<string, unknown> = {}) => ({
      id,
      sender: { kind: "agent", agentId: "a1" },
      text: `text ${id}`,
      replyToMessageId: null,
      createdAt: at("08:00:00"),
      attachments: [] as unknown[],
      ...extra,
    });
    const delivery = (id: string, messageId: string, extra: Record<string, unknown> = {}) => ({
      id,
      messageId,
      recipientAgentId: "a2",
      status: "queued",
      turnId: null,
      error: null,
      createdAt: at("08:00:01"),
      ...extra,
    });
    const draft = (id: string) => ({ ...attachment(id), createdAt: at("08:00:02") });
    const generated = (id: string) => ({
      ...attachment(id),
      size: 4,
      kind: "file",
      mimeType: "text/plain",
      previewKind: "text",
      previewUrl: null,
      sha256: "abc",
    });
    const reaction = (agentId: string, messageId: string, emoji: string, actor: unknown) => ({
      agentId,
      messageId,
      emoji,
      actor,
      updatedAt: at("08:00:03"),
    });
    const base = {
      messages: [message("m1", { attachments: [attachment("x1"), attachment("x2")] }), message("m2", { sender: { kind: "user" } })],
      deliveries: [delivery("d1", "m1"), delivery("d2", "m2", { status: "failed", error: "boom", turnId: "t1" })],
      drafts: [draft("dr1")],
      generatedAttachments: [generated("g1")],
      pausedAgentIds: ["a2"],
      idempotency: { k1: "v1" },
      reactions: [reaction("a1", "m1", "x", { kind: "user" }), reaction("a1", "m1", "y", { kind: "agent", agentId: "a2" })],
    };
    const empty = {
      messageIds: [] as string[],
      deliveryIds: [] as string[],
      draftIds: [] as string[],
      generatedAttachmentIds: [] as string[],
      reactionKeys: [] as string[],
    };
    const outboxRows = () =>
      (database.connection.prepare("SELECT id FROM file_deletion_outbox ORDER BY rowid").all() as { id: string }[]).map(
        (row) => row.id,
      );
    /** Runs the TS call, then records the Rust call with the outbox ids TS made. */
    const recordMailbox = (method: string, params: Record<string, unknown>, run: () => unknown) => {
      const before = new Set(outboxRows());
      let result: unknown;
      try {
        result = json(run());
      } catch (error) {
        result = { error: error instanceof Error ? error.message : String(error) };
      }
      const outboxIds = outboxRows().filter((id) => !before.has(id));
      recorder.steps.push({ kind: "call", method, params: { ...params, outboxIds }, result });
      return result;
    };
    const replace = (time: string, commandId: string, state: unknown, deletions: string[] = []) => {
      const now = tick(time);
      return recordMailbox(
        "db:threads.mailbox.replace",
        { commandId, state, eventType: "mailbox.updated", fileDeletions: deletions, now },
        () => database.replaceMailboxState(commandId, state as never, "mailbox.updated", deletions),
      );
    };
    const apply = (
      time: string,
      commandId: string,
      state: unknown,
      changes: Record<string, string[]>,
      deletions: string[] = [],
      writeIdempotency = true,
    ) => {
      const now = tick(time);
      const wire = { ...empty, ...changes };
      return recordMailbox(
        "db:threads.mailbox.apply",
        { commandId, state, changes: wire, eventType: "mailbox.updated", fileDeletions: deletions, writeIdempotency, now },
        () =>
          database.applyMailboxChanges(
            commandId,
            state as never,
            {
              messageIds: new Set(wire.messageIds),
              deliveryIds: new Set(wire.deliveryIds),
              draftIds: new Set(wire.draftIds),
              generatedAttachmentIds: new Set(wire.generatedAttachmentIds),
              reactionKeys: new Set(wire.reactionKeys),
            },
            "mailbox.updated",
            deletions,
            writeIdempotency,
          ),
      );
    };
    const dump = () => recorder.dump(MAILBOX_TABLES);
    recorder.call("db:threads.mailbox.readState", {}, () => database.readMailboxState());
    replace("08:01:00", "mb:1", base, ["/files/old.txt"]);
    dump();
    recorder.call("db:threads.mailbox.readState", {}, () => database.readMailboxState());
    replace("08:01:30", "mb:1", base);
    const reactionKey = (agentId: string, messageId: string, kind: string, actor: string) =>
      JSON.stringify([agentId, messageId, kind, actor]);
    const next = {
      ...base,
      messages: [
        message("m1", { text: "changed", attachments: [attachment("x2")] }),
        message("m3", { replyToMessageId: "m1", attachments: [attachment("x3")] }),
      ],
      deliveries: [delivery("d1", "m1", { status: "delivered", turnId: "t2" })],
      drafts: [],
      generatedAttachments: [generated("g1"), generated("g2")],
      pausedAgentIds: [],
      idempotency: { k1: "v1", k2: "v2" },
      reactions: [reaction("a1", "m1", "z", { kind: "user" })],
    };
    apply(
      "08:02:00",
      "mb:2",
      next,
      {
        messageIds: ["m1", "m2", "m3"],
        deliveryIds: ["d1", "d2"],
        draftIds: ["dr1"],
        generatedAttachmentIds: ["g2"],
        reactionKeys: [reactionKey("a1", "m1", "user", ""), reactionKey("a1", "m1", "agent", "a2")],
      },
      ["/files/x2.txt", "/files/x3.txt"],
    );
    dump();
    apply("08:03:00", "mb:3", next, { messageIds: ["m3"] }, [], false);
    apply("08:03:30", "mb:3", next, { messageIds: ["m3"] });
    apply("08:04:00", "mb:4", next, { reactionKeys: ["[1]"] });
    dump();
    replace("08:05:00", "mb:5", { ...next, messages: [], deliveries: [], reactions: [], generatedAttachments: [] });
    dump();
    recorder.call("db:threads.mailbox.readState", {}, () => database.readMailboxState());
    recorder.call("db:threads.mailbox.pendingFileDeletions", {}, () => database.pendingFileDeletions());
    const pending = database.pendingFileDeletions();
    recorder.callEffect("db:threads.mailbox.failFileDeletion", { id: pending[0]?.id, error: "e".repeat(2100) }, () =>
      database.failFileDeletion(pending[0]?.id ?? "", "e".repeat(2100)),
    );
    recorder.callEffect("db:threads.mailbox.completeFileDeletion", { id: pending[1]?.id }, () =>
      database.completeFileDeletion(pending[1]?.id ?? ""),
    );
    dump();
    return { name: "mailbox", steps: recorder.steps };
  } finally {
    vi.useRealTimers();
    close();
  }
}

const HISTORY_TABLES = {
  provider_history_imports:
    "SELECT session_id, thread_id, provider, external_session_id, cursor_json, state, created_at, updated_at FROM provider_history_imports ORDER BY session_id",
  provider_history_turns:
    "SELECT session_id, turn_id, turn_status, turn_started_at, complete, imported, updated_at FROM provider_history_turns ORDER BY session_id, turn_id",
  provider_history_staging:
    "SELECT rowid, session_id, turn_id, item_key, item_index, item_json, imported, updated_at FROM provider_history_staging ORDER BY session_id, turn_id, item_key",
  projection_thread_messages: WRITER_TABLES.projection_thread_messages,
  orchestration_events:
    "SELECT sequence, command_id, aggregate_type, aggregate_id, event_type, CASE WHEN aggregate_type = 'thread' THEN occurred_at END AS occurred_at, payload_json FROM orchestration_events ORDER BY sequence",
};

async function providerHistoryScenario(): Promise<Scenario> {
  const { database, close } = await open();
  vi.useFakeTimers({ toFake: ["Date"] });
  try {
    const recorder = new Recorder(database);
    const at = (time: string) => `2026-09-04T${time}.000Z`;
    const tick = (time: string) => {
      vi.setSystemTime(new Date(at(time)));
      return at(time);
    };
    const a1 = agent("a1", "Alpha", { provider: "claude", model: "claude-sonnet-5-5", threadId: "th1" });
    recorder.callEffect(
      "db:roster.replace",
      {
        commandId: "roster:1",
        agentsJson: [JSON.stringify(a1)],
        eventType: "agents.synced",
        payloadJson: JSON.stringify({ agents: [a1] }),
      },
      () => database.replaceAgents("roster:1", [a1] as never, "agents.synced"),
    );
    const dump = () => recorder.dump(HISTORY_TABLES);
    let now = tick("07:00:00");
    const ph = (op: string, params: Record<string, unknown>, run: () => unknown) =>
      recorder.call(`db:threads.providerHistory.${op}`, params, run);
    const step = (time: string) => {
      now = tick(time);
      return now;
    };
    const session = { sessionId: "s1", threadId: "th1", provider: "claude", externalSessionId: "ext-1" };
    ph("ensureImport", { ...session, now }, () => database.ensureProviderHistoryImport(session));
    ph("ensureImport", { ...session, now: step("07:00:01") }, () => database.ensureProviderHistoryImport(session));
    ph("ensureImport", { ...session, externalSessionId: "ext-2", now: step("07:00:02") }, () =>
      database.ensureProviderHistoryImport({ ...session, externalSessionId: "ext-2" }),
    );
    ph("ensureImport", { ...session, sessionId: "s2", provider: "grok", now: step("07:00:03") }, () =>
      database.ensureProviderHistoryImport({ ...session, sessionId: "s2", provider: "grok" }),
    );
    const stage = (time: string, fragment: Record<string, unknown>, cursor?: unknown, sessionId = "s1") => {
      const now = step(time);
      const params: Record<string, unknown> = { sessionId, fragment, now, cursorGiven: cursor !== undefined };
      if (cursor !== undefined) params.cursor = cursor;
      return ph("stageFragment", params, () =>
        database.stageProviderHistoryFragment({ sessionId, fragment: fragment as never, cursor }),
      );
    };
    stage("07:01:00", { turnId: "t1", status: "running", startedAt: 1000, complete: false, items: [
      { type: "userMessage", id: "i1", text: "hi", content: [{ type: "text", text: "hi" }], extra: { a: 1 } },
      { type: "agentMessage", text: "hel" },
      { type: "reasoning", id: "r1", summary: ["a", "b"], content: ["c"] },
    ] }, { page: 1 });
    stage("07:01:01", { turnId: "t1", complete: false, items: [
      { type: "userMessage", id: "i1", text: "hi", content: [{ type: "text", text: "hi" }], extra: { a: 1 } },
      { type: "agentMessage", text: "hel" },
      { type: "reasoning", id: "r1", summary: ["a", "b"], content: ["c"] },
    ] });
    stage("07:01:02", { turnId: "t1", complete: false, items: [
      { type: "agentMessage", id: "i2", text: "hel" },
      { type: "agentMessage", id: "i2", text: "hello" },
      { type: "agentMessage", id: "i2", text: "lo" },
      { type: "agentMessage", id: "i2", text: "xyz" },
    ] }, null);
    stage("07:01:03", { turnId: "t1", itemOffset: 10, complete: true, status: "completed", items: [
      { type: "tool", id: "i3", name: "bash", arguments: { cmd: "ls" }, result: null, clientId: null, toolKind: "shell", status: "ok", phase: "final_answer" },
    ] });
    stage("07:01:04", { turnId: "t1", complete: true, items: [{ type: "bad", id: null, status: 7 }] });
    stage("07:01:05", { turnId: "t1", complete: true, items: [{ id: "nt" }] });
    stage("07:01:06", { turnId: "t2", complete: false, items: [{ type: "agentMessage", id: "j1", text: "later", content: "oops" }] });
    stage("07:01:07", { turnId: "t3", startedAt: 1000, complete: true, items: [{ type: "agentMessage", text: "third" }] }, { page: 2 });
    stage("07:01:08", { turnId: "t4", startedAt: 2500.5, complete: true, items: [] });
    stage("07:01:09", { turnId: "t1", items: [] }, undefined, "ghost");
    dump();
    for (const input of [{}, { limit: 2 }, { limit: 1 }, { limit: 0 }, { limit: 1000 }])
      ph("readStagedTurnPage", { sessionId: "s1", ...input }, () => database.stagedProviderHistoryTurnPage("s1", input));
    ph("readStagedTurnPage", { sessionId: "s1", limit: 1, after: { startedAt: 1000, turnId: "t3" } }, () =>
      database.stagedProviderHistoryTurnPage("s1", { limit: 1, after: { startedAt: 1000, turnId: "t3" } }),
    );
    ph("readStagedTurnPage", { sessionId: "s1", after: { startedAt: null, turnId: "t9" } }, () =>
      database.stagedProviderHistoryTurnPage("s1", { after: { startedAt: null, turnId: "t9" } }),
    );
    for (const input of [
      { sessionId: "s1", turnId: "t1" },
      { sessionId: "s1", turnId: "t1", afterIndex: 1, limit: 2 },
      { sessionId: "s1", turnId: "t1", pendingOnly: true },
      { sessionId: "s1", turnId: "t2" },
    ])
      ph("readStagedItems", input, () => database.stagedProviderHistoryItems(input));
    ph("readImport", { sessionId: "s1" }, () => database.providerHistoryImport("s1"));
    ph("readImport", { sessionId: "none" }, () => database.providerHistoryImport("none"));
    dump();
    ph("markTurnImported", { sessionId: "s1", turnId: "t3", now: step("07:02:01") }, () =>
      database.markProviderHistoryTurnImported("s1", "t3"),
    );
    // importProviderHistoryMessages: one transaction of writer upserts and progress marks.
    const importMessages = (
      time: string,
      turnId: string,
      messages: Record<string, unknown>[],
      progress: Record<string, unknown>,
    ) => {
      const now = step(time);
      const eventsBefore = (
        database.connection.prepare("SELECT COALESCE(MAX(sequence), 0) AS n FROM orchestration_events").get() as {
          n: number;
        }
      ).n;
      const activitiesBefore = (
        database.connection.prepare("SELECT COALESCE(MAX(rowid), 0) AS n FROM projection_thread_activities").get() as {
          n: number;
        }
      ).n;
      let result: unknown = "<ignore>";
      try {
        database.importProviderHistoryMessages({
          sessionId: "s1",
          turnId,
          agentId: "a1",
          threadId: "th1",
          messages: messages as never,
          detail: { why: "import" },
          ...(progress as { complete: boolean }),
        });
      } catch (error) {
        result = { error: (error as Error).message };
      }
      const commands = (
        database.connection
          .prepare("SELECT command_id FROM orchestration_events WHERE sequence > ? ORDER BY sequence")
          .all(eventsBefore) as { command_id: string }[]
      ).map((row) => row.command_id);
      const activities = (
        database.connection
          .prepare("SELECT activity_id FROM projection_thread_activities WHERE rowid > ? ORDER BY rowid")
          .all(activitiesBefore) as { activity_id: string }[]
      ).map((row) => row.activity_id);
      recorder.steps.push({
        kind: "call",
        method: "db:threads.providerHistory.importMessages",
        params: {
          sessionId: "s1",
          turnId,
          ...progress,
          now,
          upserts: messages.map((message, index) => ({
            agentId: "a1",
            threadId: "th1",
            message,
            eventType: "provider-history.message-imported",
            detail: { why: "import" },
            commandId: commands[index] ?? `missing:${index}`,
            activityId: activities[index] ?? `missing:${index}`,
            now,
          })),
        },
        result,
      });
    };
    const imported = (id: string, extra: Record<string, unknown> = {}) => ({
      id,
      text: `imported ${id}`,
      createdAt: at("07:05:00"),
      author: "assistant",
      status: "completed",
      turnId: "t2",
      ...extra,
    });
    importMessages("07:02:30", "t1", [imported("h0")], { throughItemIndex: 1, complete: true, compact: true });
    importMessages("07:02:31", "t3", [], { complete: true, compact: true });
    importMessages("07:02:32", "t1", [imported("hx")], { throughItemIndex: -1, complete: false });
    dump();
    ph("readStagedItems", { sessionId: "s1", turnId: "t1" }, () => database.stagedProviderHistoryItems({ sessionId: "s1", turnId: "t1" }));
    stage("07:03:00", { turnId: "t1", itemOffset: 10, complete: true, status: "completed", items: [
      { type: "tool", id: "i3", name: "bash", arguments: { cmd: "ls" }, result: null, clientId: null, toolKind: "shell", status: "ok", phase: "final_answer" },
    ] });
    stage("07:03:01", { turnId: "t1", complete: true, items: [{ type: "agentMessage", id: "i2", text: "xyz changed" }] });
    dump();
    let after = 0;
    for (let round = 0; round < 4; round += 1) {
      const batch = database.compactImportedProviderHistory(after);
      recorder.steps.push({
        kind: "call",
        method: "db:threads.providerHistory.compactImportedItems",
        params: { afterRowId: after },
        result: json(batch),
      });
      if (batch.lastRowId === null) break;
      after = batch.lastRowId;
    }
    dump();
    ph("dropCompactedItems", { sessionId: "s1", turnId: "t3" }, () => database.dropCompactedProviderHistoryItems("s1", "t3"));
    ph("markImportState", { sessionId: "s1", state: "complete", now: step("07:04:00") }, () =>
      database.markProviderHistoryImportState("s1", "complete"),
    );
    ph("markImportState", { sessionId: "s1", state: "failed", cursorGiven: true, cursor: { x: [1, 2] }, now: step("07:04:01") }, () =>
      database.markProviderHistoryImportState("s1", "failed", { x: [1, 2] }),
    );
    ph("markImportState", { sessionId: "ghost", state: "failed", now: step("07:04:02") }, () =>
      database.markProviderHistoryImportState("ghost", "failed"),
    );
    dump();

    importMessages("07:05:00", "t2", [imported("h1"), imported("h2", { text: "two" })], { throughItemIndex: 0, complete: true });
    dump();
    return { name: "provider-history", steps: recorder.steps };
  } finally {
    vi.useRealTimers();
    close();
  }
}

async function hostedSiteScenario(): Promise<Scenario> {
  const { database, close } = await open();
  vi.useFakeTimers({ toFake: ["Date"] });
  try {
    const recorder = new Recorder(database);
    const at = (time: string) => `2026-09-05T${time}.000Z`;
    vi.setSystemTime(new Date(at("06:00:00")));
    const host = "shop.codebot.example";
    const urls: [string, string | null][] = [
      [`https://${host}/`, host],
      [`https://${host}`, host],
      [`https://${host}/?`, host],
      [`https://${host}/#`, host],
      [`https://${host}/?a=1`, host],
      [`https://${host}/#x`, host],
      [`https://${host}/a`, host],
      [`https://${host}/a/..`, host],
      [`https://${host}/./`, host],
      [`https://${host}//`, host],
      [`https://${host}:443/`, host],
      [`https://${host}:8443/`, host],
      [`https://user@${host}/`, host],
      [`https://@${host}/`, host],
      [`https://:@${host}/`, host],
      [`https://user:pw@${host}/`, host],
      [`HTTPS://SHOP.CODEBOT.EXAMPLE/`, host],
      [`  https://${host}/  `, host],
      [`https:${host}/`, host],
      [`https:\\\\${host}\\`, host],
      [`https://%73hop.codebot.example/`, host],
      [`https://shop.codebot.example./`, host],
      [`https://sh\top.codebot.example/`, host],
      [`https://\uff53hop.codebot.example/`, host],
      [`https://shop.codebot.example/`, "Shop.codebot.example"],
      [`http://shop.codebot.localhost:3000/`, host],
      [`http://shop.codebot.localhost:1023/`, host],
      [`http://shop.codebot.localhost:65535/`, host],
      [`http://shop.codebot.localhost:65536/`, host],
      [`http://shop.codebot.localhost:80/`, host],
      [`http://shop.codebot.localhost/`, host],
      [`http://shop.codebot.example:3000/`, host],
      [`http://other.codebot.localhost:3000/`, host],
      [`ftp://${host}/`, host],
      [`https://${host}/`, null],
      [`not a url`, host],
      [`https://xn--80ak6aa92e.codebot.example/`, "xn--80ak6aa92e.codebot.example"],
      [`https://xn--a.codebot.example/`, "xn--a.codebot.example"],
      [`https://xn--bcher-kva.codebot.example/`, "xn--bcher-kva.codebot.example"],
      [`https://b\u00fccher.codebot.example/`, "xn--bcher-kva.codebot.example"],
      [`https://b\u00fccher.codebot.example/`, "b\u00fccher.codebot.example"],
      [`https://XN--BCHER-KVA.codebot.example/`, "xn--bcher-kva.codebot.example"],
      [`https://a..codebot.example/`, "a..codebot.example"],
      [`https://-a.codebot.example/`, "-a.codebot.example"],
      [`https://a_b.codebot.example/`, "a_b.codebot.example"],
      [`https://a b.codebot.example/`, "a b.codebot.example"],
      [`https://a%20b.codebot.example/`, "a%20b.codebot.example"],
      [`https://codebot.example/`, "codebot.example"],
      [`https://.codebot.example/`, ".codebot.example"],
      [`https://127.0.0.1/`, "127.0.0.1"],
    ];
    const key = (n: number) => `op${n}`;
    const base = { agentId: "a1", threadId: "th1", turnId: "t1", createdAt: at("06:00:00") };
    let n = 0;
    for (const [url, hostname] of urls) {
      n += 1;
      const event = {
        ...base,
        event: { action: "publish", status: "running", operationId: key(n), siteId: "s1", title: "Shop", hostname, url },
      };
      const params = { event };
      recorder.call("db:threads.hosted.recordActive", params, () => {
        database.recordActiveHostedSiteConversationEvent(event as never);
        return null;
      });
    }
    recorder.call("db:threads.hosted.activeEvents", {}, () => database.activeHostedSiteConversationEvents());
    recorder.dump({
      orchestration_events:
        "SELECT sequence, command_id, aggregate_type, aggregate_id, event_type, CASE WHEN aggregate_type = 'thread' THEN occurred_at END AS occurred_at, payload_json FROM orchestration_events ORDER BY sequence",
    });
    const active = (extra: Record<string, unknown>, top: Record<string, unknown> = {}) => ({
      ...base,
      ...top,
      event: { action: "replace", status: "running", operationId: "x1", siteId: "s9", title: "T", hostname: host, url: `https://${host}/`, ...extra },
    });
    for (const event of [
      active({ title: "  " }),
      active({ title: "x".repeat(121) }),
      active({ siteId: null }),
      active({ siteId: "" }),
      active({ action: "publish", siteId: "s", hostname: null, url: null }),
      active({ action: "publish", siteId: null, hostname: null, url: null }),
      active({ hostname: null, url: `https://${host}/` }),
      active({ hostname: null, url: null }),
      active({ action: "nope" }),
      active({ status: "failed" }),
      active({ extra: { deep: [1, 2] } }),
      active({}, { threadId: "" }),
      active({}, { turnId: 5 }),
    ]) {
      n += 1;
      const wired = { ...event, event: { ...event.event, operationId: key(n) } };
      recorder.call("db:threads.hosted.recordActive", { event: wired }, () => {
        database.recordActiveHostedSiteConversationEvent(wired as never);
        return null;
      });
    }
    recorder.call("db:threads.hosted.activeEvents", {}, () => database.activeHostedSiteConversationEvents());
    recorder.callEffect("db:threads.hosted.deleteActive", { agentId: "a1", operationId: key(1) }, () =>
      database.deleteActiveHostedSiteConversationEvent("a1", key(1)),
    );
    recorder.dump({
      orchestration_events:
        "SELECT sequence, command_id, aggregate_type, aggregate_id, event_type, CASE WHEN aggregate_type = 'thread' THEN occurred_at END AS occurred_at, payload_json FROM orchestration_events ORDER BY sequence",
      orchestration_command_receipts:
        "SELECT command_id, first_sequence, last_sequence, result_json FROM orchestration_command_receipts ORDER BY command_id",
    });

    const pending = (extra: Record<string, unknown> = {}, details: Record<string, unknown> = {}) => {
      const status = (extra.status as string | undefined) ?? "succeeded";
      const operationId = (extra.operationId as string | undefined) ?? "p1";
      return {
        agentId: "a1",
        threadId: "th1",
        turnId: "t1",
        operationId,
        action: "publish",
        status,
        details: { siteId: "s1", title: "Shop", hostname: host, url: `https://${host}/`, ...details },
        markerCommandId: `hosted-site-event:a1:${operationId}:${status}`,
        createdAt: at("06:10:00"),
        ...extra,
      };
    };
    for (const event of [
      pending(),
      pending({ operationId: "p2", status: "failed", action: "publish" }, { siteId: null, hostname: null, url: null }),
      pending({ operationId: "p3", status: "failed" }),
      pending({ operationId: "p4", status: "interrupted", action: "delete" }),
      pending({ operationId: "p5", status: "running" }),
      pending({ operationId: "p6", markerCommandId: "wrong" }),
      pending({ operationId: "p7" }, { title: "" }),
      pending({ operationId: "p8" }, { url: "https://bad.example/" }),
      pending({ operationId: "p9", status: "cancelled", action: "replace" }, { extraKey: true }),
      pending({ operationId: "p11" }, { url: `http://shop.codebot.localhost:4000/` }),
      pending({ operationId: "p12" }, { hostname: "xn--80ak6aa92e.codebot.example", url: "https://xn--80ak6aa92e.codebot.example/" }),
    ]) {
      recorder.call("db:threads.hosted.recordPending", { event }, () => {
        database.recordPendingHostedSiteTerminalEvent(event as never);
        return null;
      });
    }
    recorder.call("db:threads.hosted.pendingEvents", {}, () => database.pendingHostedSiteTerminalEvents());
    recorder.sql(
      "INSERT INTO orchestration_command_receipts (command_id, first_sequence, last_sequence, result_json, accepted_at) VALUES (?, 1, 1, 'null', '2026-09-05T06:00:00.000Z')",
      "hosted-site-event:a1:p1:succeeded",
    );
    recorder.call("db:threads.hosted.pendingEvents", {}, () => database.pendingHostedSiteTerminalEvents());
    recorder.callEffect("db:threads.hosted.deletePending", { agentId: "a1", operationId: "p3", status: "failed" }, () =>
      database.deletePendingHostedSiteTerminalEvent("a1", "p3", "failed"),
    );
    recorder.call("db:threads.hosted.pendingEvents", {}, () => database.pendingHostedSiteTerminalEvents());
    recorder.dump({
      orchestration_events:
        "SELECT sequence, command_id, aggregate_type, aggregate_id, event_type, CASE WHEN aggregate_type = 'thread' THEN occurred_at END AS occurred_at, payload_json FROM orchestration_events ORDER BY sequence",
    });
    return { name: "hosted-site", steps: recorder.steps };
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
    await writerScenario(),
    await queriesScenario(),
    await mailboxScenario(),
    await providerHistoryScenario(),
    await hostedSiteScenario(),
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
