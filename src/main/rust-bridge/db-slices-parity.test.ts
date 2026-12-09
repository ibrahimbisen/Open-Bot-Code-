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
import { AgentRoutineStore } from "../../backend/agent-routine-store";
import { ChannelRoutineStore } from "../../backend/channel-routine-store";
import { ChannelStore } from "../../backend/channel-store";
import { CodeBotDatabase } from "../../backend/codebot-database";
import { ConversationReadStore } from "../../backend/conversation-read-store";
import { recordUsageMessage, type UsageSample } from "../../backend/database/agent-usage";
import { CONVERSATION_UPDATED } from "../../backend/database/conversation-writer";
import { recordDeletedThreadHistory, recordDeletedThreadMessage } from "../../backend/database/deleted-thread-messages";
import { storagePlacementPage, storageThreadSize, storageThreads } from "../../backend/database/storage-usage-queries";
import { refreshThreadOrder } from "../../backend/database/thread-message-order";
import { CATALOG_PIN_MOVES, McpServerStore } from "../../backend/mcp-server-store";
import { directThreadId, TeamChatStore } from "../../backend/team-chat-store";
import { WebhookRouteStore } from "../../backend/webhook-route-store";
import { WorkflowGitHubStore } from "../../backend/workflows/workflow-github-store";
import { nodeTimezone } from "../../backend/workflows/workflow-graph";
import { WorkflowRunStore } from "../../backend/workflows/workflow-run-store";
import { WorkflowStore } from "../../backend/workflows/workflow-store";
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
        .prepare(
          "SELECT count(*) AS n FROM orchestration_events WHERE aggregate_type = 'thread' AND aggregate_id = 'th1'",
        )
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
      const result = json(
        database.persistConversation(snapshot as never, "turn.updated", { turnId: active }, commandId),
      );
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
        message("r2", "assistant", "09:10:20", {
          turnId: "t2",
          text: "\u4f60\u597d\u4e16\u754c and \u00c4PFEL",
          replyToMessageId: "u1",
        }),
        message("u3", "user", "09:10:40", { turnId: "t2", steered: true, text: "steer it" }),
        message("r3", "assistant", "09:10:50", { turnId: "t2", status: "streaming", text: "partial" }),
        message("e1", "assistant", "09:11:00", { itemType: "routine-event:a", text: "hello routine" }),
        message("e2", "assistant", "09:11:10", { itemType: "setting-link:b" }),
        message("e3", "assistant", "09:11:20", { itemType: "hosted-site-event:c" }),
        message("e4", "assistant", "09:11:30", { itemType: "routine_quiet_answer", text: "hello quiet" }),
        message("e5", "assistant", "09:11:40", { itemType: "routine-run-event:d" }),
        message("u4", "user", "09:20:00", {
          turnId: "t3",
          attachments: [file("f2", "photo_01.png"), file("f3", "notes.txt")],
        }),
        message("r4", "assistant", "09:20:30", { turnId: "t3", itemType: "final_answer", text: "visual" }),
        message("l1", "assistant", "09:21:00", { text: "no turn message" }),
      ],
      "09:21:10",
    );
    persist(
      "a2",
      "th2",
      "t9",
      [message("x1", "user", "09:30:00", { turnId: "t9", text: "Hello from Beta" })],
      "09:30:10",
    );
    for (const side of ["th3", "th4"]) {
      recorder.sql(
        "INSERT INTO projection_threads (thread_id, agent_id, title, active_turn_id, created_at, updated_at, last_event_sequence) VALUES (?, 'a1', 'T', NULL, ?, ?, 0)",
        side,
        at("09:39:00"),
        at("09:39:00"),
      );
    }
    persist(
      "a1",
      "th3",
      "t7",
      [message("s1", "user", "09:40:00", { turnId: "t7", text: "side thread hello" })],
      "09:40:10",
    );
    persist(
      "a1",
      "th4",
      "t8",
      [message("s2", "user", "09:41:00", { turnId: "t8", text: "archived side hello" })],
      "09:41:10",
    );
    recorder.sql(
      "INSERT INTO projection_agent_threads (thread_id, agent_id, legacy_task_id, origin, title, title_source, created_at, updated_at, archived_at, last_event_sequence) VALUES (?, ?, ?, 'user', 'Side', 'auto', ?, ?, ?, 0)",
      "th3",
      "a1",
      "task-3",
      at("09:40:00"),
      at("09:40:00"),
      null,
    );
    recorder.sql(
      "INSERT INTO projection_agent_threads (thread_id, agent_id, legacy_task_id, origin, title, title_source, created_at, updated_at, archived_at, last_event_sequence) VALUES (?, ?, ?, 'user', 'Old', 'auto', ?, ?, ?, 0)",
      "th4",
      "a1",
      "task-4",
      at("09:41:00"),
      at("09:41:00"),
      at("09:50:00"),
    );
    recorder.sql(
      "INSERT OR REPLACE INTO projection_turns (turn_id, thread_id, status, started_at, last_event_sequence) VALUES (?, ?, 'running', ?, 5)",
      "t2",
      "th1",
      at("09:10:00"),
    );
    recorder.sql(
      "INSERT OR REPLACE INTO projection_turns (turn_id, thread_id, status, started_at, last_event_sequence) VALUES (?, ?, 'completed', ?, 3)",
      "t1",
      "th1",
      at("09:00:00"),
    );

    q("read", { agentId: "a1", threadId: "th1" }, () => database.readConversation("a1", "th1"));
    q("read", { agentId: "a1", threadId: null }, () => database.readConversation("a1", null));
    q("read", { agentId: "a2", threadId: "th1" }, () => database.readConversation("a2", "th1"));
    q("readTurn", { agentId: "a1", threadId: "th1", turnId: "t2" }, () =>
      database.readTurnConversation("a1", "th1", "t2"),
    );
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
      {
        excludeRoutineEvents: true,
        excludeRoutineRunEvents: true,
        excludeHostedSiteEvents: true,
        excludeRoutineQuietAnswers: true,
        excludeSettingLinks: true,
      },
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
    q(
      "page",
      { agentId: "a1", threadId: "th1", anchor: { type: "before", cursor: "!!" }, limit: 3, exclusions: {} },
      () => database.readConversationPage("a1", "th1", { type: "before", cursor: "!!" }, 3, {}),
    );
    const v1 = Buffer.from(
      JSON.stringify({ version: 1, createdAt: at("09:10:20"), ordinal: 0, messageId: "r2" }),
      "utf8",
    ).toString("base64url");
    q(
      "page",
      { agentId: "a1", threadId: "th1", anchor: { type: "before", cursor: v1 }, limit: 4, exclusions: {} },
      () => database.readConversationPage("a1", "th1", { type: "before", cursor: v1 }, 4, {}),
    );
    const v1Missing = Buffer.from(
      JSON.stringify({ version: 1, createdAt: at("09:10:20"), ordinal: 4, messageId: "gone" }),
      "utf8",
    ).toString("base64url");
    q(
      "page",
      { agentId: "a1", threadId: "th1", anchor: { type: "before", cursor: v1Missing }, limit: 4, exclusions: {} },
      () => database.readConversationPage("a1", "th1", { type: "before", cursor: v1Missing }, 4, {}),
    );

    for (const id of ["u1", "r2", "l1", "w0", "missing"]) {
      q("cursorAt", { threadId: "th1", messageId: id }, () => database.conversationCursorAt("th1", id));
      q("countBefore", { threadId: "th1", messageId: id, exclusions: {} }, () =>
        database.conversationCountBefore("th1", id),
      );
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
    for (const [query, limit] of [
      ["", 2],
      ["report final", 5],
      ["PHOTO_", 5],
      ["txt", 1],
      ["%", 5],
    ] as const) {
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
      messages: [
        message("m1", { attachments: [attachment("x1"), attachment("x2")] }),
        message("m2", { sender: { kind: "user" } }),
      ],
      deliveries: [delivery("d1", "m1"), delivery("d2", "m2", { status: "failed", error: "boom", turnId: "t1" })],
      drafts: [draft("dr1")],
      generatedAttachments: [generated("g1")],
      pausedAgentIds: ["a2"],
      idempotency: { k1: "v1" },
      reactions: [
        reaction("a1", "m1", "x", { kind: "user" }),
        reaction("a1", "m1", "y", { kind: "agent", agentId: "a2" }),
      ],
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
        {
          commandId,
          state,
          changes: wire,
          eventType: "mailbox.updated",
          fileDeletions: deletions,
          writeIdempotency,
          now,
        },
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
    stage(
      "07:01:00",
      {
        turnId: "t1",
        status: "running",
        startedAt: 1000,
        complete: false,
        items: [
          { type: "userMessage", id: "i1", text: "hi", content: [{ type: "text", text: "hi" }], extra: { a: 1 } },
          { type: "agentMessage", text: "hel" },
          { type: "reasoning", id: "r1", summary: ["a", "b"], content: ["c"] },
        ],
      },
      { page: 1 },
    );
    stage("07:01:01", {
      turnId: "t1",
      complete: false,
      items: [
        { type: "userMessage", id: "i1", text: "hi", content: [{ type: "text", text: "hi" }], extra: { a: 1 } },
        { type: "agentMessage", text: "hel" },
        { type: "reasoning", id: "r1", summary: ["a", "b"], content: ["c"] },
      ],
    });
    stage(
      "07:01:02",
      {
        turnId: "t1",
        complete: false,
        items: [
          { type: "agentMessage", id: "i2", text: "hel" },
          { type: "agentMessage", id: "i2", text: "hello" },
          { type: "agentMessage", id: "i2", text: "lo" },
          { type: "agentMessage", id: "i2", text: "xyz" },
        ],
      },
      null,
    );
    stage("07:01:03", {
      turnId: "t1",
      itemOffset: 10,
      complete: true,
      status: "completed",
      items: [
        {
          type: "tool",
          id: "i3",
          name: "bash",
          arguments: { cmd: "ls" },
          result: null,
          clientId: null,
          toolKind: "shell",
          status: "ok",
          phase: "final_answer",
        },
      ],
    });
    stage("07:01:04", { turnId: "t1", complete: true, items: [{ type: "bad", id: null, status: 7 }] });
    stage("07:01:05", { turnId: "t1", complete: true, items: [{ id: "nt" }] });
    stage("07:01:06", {
      turnId: "t2",
      complete: false,
      items: [{ type: "agentMessage", id: "j1", text: "later", content: "oops" }],
    });
    stage(
      "07:01:07",
      { turnId: "t3", startedAt: 1000, complete: true, items: [{ type: "agentMessage", text: "third" }] },
      { page: 2 },
    );
    stage("07:01:08", { turnId: "t4", startedAt: 2500.5, complete: true, items: [] });
    stage("07:01:09", { turnId: "t1", items: [] }, undefined, "ghost");
    dump();
    for (const input of [{}, { limit: 2 }, { limit: 1 }, { limit: 0 }, { limit: 1000 }])
      ph("readStagedTurnPage", { sessionId: "s1", ...input }, () =>
        database.stagedProviderHistoryTurnPage("s1", input),
      );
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
    ph("readStagedItems", { sessionId: "s1", turnId: "t1" }, () =>
      database.stagedProviderHistoryItems({ sessionId: "s1", turnId: "t1" }),
    );
    stage("07:03:00", {
      turnId: "t1",
      itemOffset: 10,
      complete: true,
      status: "completed",
      items: [
        {
          type: "tool",
          id: "i3",
          name: "bash",
          arguments: { cmd: "ls" },
          result: null,
          clientId: null,
          toolKind: "shell",
          status: "ok",
          phase: "final_answer",
        },
      ],
    });
    stage("07:03:01", {
      turnId: "t1",
      complete: true,
      items: [{ type: "agentMessage", id: "i2", text: "xyz changed" }],
    });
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
    ph("dropCompactedItems", { sessionId: "s1", turnId: "t3" }, () =>
      database.dropCompactedProviderHistoryItems("s1", "t3"),
    );
    ph("markImportState", { sessionId: "s1", state: "complete", now: step("07:04:00") }, () =>
      database.markProviderHistoryImportState("s1", "complete"),
    );
    ph(
      "markImportState",
      { sessionId: "s1", state: "failed", cursorGiven: true, cursor: { x: [1, 2] }, now: step("07:04:01") },
      () => database.markProviderHistoryImportState("s1", "failed", { x: [1, 2] }),
    );
    ph("markImportState", { sessionId: "ghost", state: "failed", now: step("07:04:02") }, () =>
      database.markProviderHistoryImportState("ghost", "failed"),
    );
    dump();

    importMessages("07:05:00", "t2", [imported("h1"), imported("h2", { text: "two" })], {
      throughItemIndex: 0,
      complete: true,
    });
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
        event: {
          action: "publish",
          status: "running",
          operationId: key(n),
          siteId: "s1",
          title: "Shop",
          hostname,
          url,
        },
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
      event: {
        action: "replace",
        status: "running",
        operationId: "x1",
        siteId: "s9",
        title: "T",
        hostname: host,
        url: `https://${host}/`,
        ...extra,
      },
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
      pending(
        { operationId: "p12" },
        { hostname: "xn--80ak6aa92e.codebot.example", url: "https://xn--80ak6aa92e.codebot.example/" },
      ),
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

/** Set (or with `undefined` delete) a nested path of a deep copy. */
function withPath<T>(base: T, path: (string | number)[], value: unknown): T {
  const copy = structuredClone(base) as Record<string | number, unknown>;
  let target = copy;
  for (const key of path.slice(0, -1)) target = target[key] as Record<string | number, unknown>;
  const last = path[path.length - 1] as string | number;
  if (value === undefined) delete target[last];
  else target[last] = value;
  return copy as T;
}

const ROUTINE_TABLES_DUMP = {
  projection_agent_routines:
    "SELECT routine_id, agent_id, name, instruction, active, timezone, limit_policy, missed_policy, run_in, created_at, updated_at, last_event_sequence FROM projection_agent_routines ORDER BY routine_id",
  projection_routine_triggers:
    "SELECT trigger_id, routine_id, schedule_json, next_run_at, created_at, updated_at, last_event_sequence FROM projection_routine_triggers ORDER BY trigger_id",
  projection_routine_webhooks:
    "SELECT routine_id, route_id, event_type, filters_json, url, created_at, updated_at FROM projection_routine_webhooks ORDER BY routine_id",
  projection_routine_runs:
    "SELECT run_id, routine_id, agent_id, trigger_id, run_kind, run_source, scheduled_for, routine_name, instruction, delivery_id, status, error, missed_count, missed_until, created_at, updated_at, last_event_sequence FROM projection_routine_runs ORDER BY run_id",
  projection_channel_routines:
    "SELECT routine_id, channel_id, name, instruction, active, timezone, limit_policy, missed_policy, created_at, updated_at, last_event_sequence FROM projection_channel_routines ORDER BY routine_id",
  projection_channel_routine_triggers:
    "SELECT trigger_id, routine_id, schedule_json, next_run_at, created_at, updated_at, last_event_sequence FROM projection_channel_routine_triggers ORDER BY trigger_id",
  projection_channel_routine_runs:
    "SELECT run_id, routine_id, channel_id, trigger_id, run_kind, run_source, scheduled_for, routine_name, instruction, request_message_id, status, error, missed_count, missed_until, created_at, updated_at, last_event_sequence FROM projection_channel_routine_runs ORDER BY run_id",
  projection_webhook_route_revocations:
    "SELECT route_id, created_at FROM projection_webhook_route_revocations ORDER BY route_id",
  projection_webhook_receipts:
    "SELECT receipt_id, owner_kind, routine_id, delivery_id FROM projection_webhook_receipts ORDER BY receipt_id",
  orchestration_events:
    "SELECT sequence, command_id, aggregate_type, aggregate_id, event_type, CASE WHEN aggregate_type = 'thread' THEN occurred_at END AS occurred_at, payload_json FROM orchestration_events ORDER BY sequence",
};

/** The routine and run shapes of the TS stores renamed to the owner-neutral shapes of `db:routines.*`. */
function ownedShape(value: unknown): unknown {
  if (Array.isArray(value)) return value.map(ownedShape);
  if (value === null || typeof value !== "object") return value;
  const out: Record<string, unknown> = {};
  for (const [key, entry] of Object.entries(value as Record<string, unknown>)) {
    const name =
      key === "agentId" || key === "channelId"
        ? "ownerId"
        : key === "deliveryId" || key === "requestMessageId"
          ? "handleId"
          : key;
    out[name] = key === "routine" || key === "trigger" || key === "run" ? ownedShape(entry) : entry;
  }
  return out;
}

async function routinesScenario(): Promise<Scenario> {
  const { database, close } = await open();
  vi.useFakeTimers({ toFake: ["Date"] });
  try {
    const recorder = new Recorder(database);
    const at = (time: string, day = "01") => `2026-10-${day}T${time}.000Z`;
    const tick = (time: string, day = "01") => {
      vi.setSystemTime(new Date(at(time, day)));
      return at(time, day);
    };
    const store = new AgentRoutineStore(database);
    const channels = new ChannelRoutineStore(database);
    const a1 = agent("a1", "Alpha", { threadId: "th1" });
    const a2 = agent("a2", "Beta", { threadId: "th2" });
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
    recorder.sql("INSERT INTO projection_channels (channel_id, channel_json) VALUES ('c1', '{}')");
    const dump = () => recorder.dump(ROUTINE_TABLES_DUMP);
    const lastSuffix = () => {
      const row = database.connection
        .prepare("SELECT command_id FROM orchestration_events ORDER BY sequence DESC LIMIT 1")
        .get() as { command_id: string };
      return row.command_id.slice(row.command_id.lastIndexOf(":") + 1);
    };
    /** Runs a TS call and records the Rust call with the ids TS made; the result is compared as owner-neutral JSON. */
    const call = (method: string, params: Record<string, unknown>, run: () => unknown) => {
      let result: unknown;
      try {
        result = json(ownedShape(run()));
      } catch (error) {
        result = {
          error: error instanceof Error ? error.message : String(error),
          code: (error as { code?: string }).code,
        };
      }
      recorder.steps.push({ kind: "call", method, params, result });
      return result as Record<string, never>;
    };
    const A = { kind: "agent" };
    const C = { kind: "channel" };

    // Create four routines: daily, hourly, a one-time one, an interval with an unreadable anchor.
    let now = tick("08:00:00");
    const created: Record<string, unknown>[] = [];
    const create = (input: Record<string, unknown>, extra: Record<string, unknown> = {}) => {
      const { agentId, ...fields } = input;
      let routine: unknown;
      let error: unknown;
      try {
        routine = store.create(input as never, new Date(now));
      } catch (caught) {
        error = caught;
      }
      if (error) {
        recorder.steps.push({ kind: "call", method: "db:routines.create", params: {}, result: "<ignore>" });
        return null;
      }
      const made = routine as {
        id: string;
        limitPolicy: string;
        missedPolicy: string;
        runIn?: string;
        trigger: { id: string; schedule: unknown };
      };
      recorder.steps.push({
        kind: "call",
        method: "db:routines.create",
        params: {
          ...A,
          ownerId: agentId,
          routineId: made.id,
          triggerId: made.trigger.id,
          now,
          name: fields.name,
          instruction: fields.instruction,
          active: fields.active,
          timezone: fields.timezone,
          schedule: made.trigger.schedule,
          limitPolicy: made.limitPolicy,
          missedPolicy: made.missedPolicy,
          ...(made.runIn ? { runIn: made.runIn } : {}),
          payload: { ...fields, ownerId: agentId },
          ...extra,
        },
        result: json(ownedShape(made)),
      });
      created.push(made as never);
      return made;
    };
    create({
      agentId: "a1",
      name: "  Morning  ",
      instruction: "Say hi",
      active: true,
      timezone: "UTC",
      schedule: { kind: "daily", time: "09:00" },
      runIn: "thread",
    });
    create({
      agentId: "a1",
      name: "Hourly",
      instruction: "Check mail",
      active: true,
      timezone: "Europe/Berlin",
      schedule: { kind: "hourly", minute: 30 },
      limitPolicy: "skip",
      missedPolicy: "run-once",
    });
    create({
      agentId: "a2",
      name: "Once",
      instruction: "Launch",
      active: true,
      timezone: "America/New_York",
      schedule: { kind: "once", date: "2026-10-20", time: "10:00" },
    });
    create({
      agentId: "a2",
      name: "Every",
      instruction: "Poll",
      active: false,
      timezone: "UTC",
      schedule: { kind: "interval", amount: 90, unit: "minutes", anchorAt: "2026-10-01T00:00:00.000Z" },
    });
    const ids = created.map((routine) => (routine as { id: string }).id);
    dump();

    for (const agentId of ["a1", "a2", "none"])
      call("db:routines.list", { ...A, ownerId: agentId }, () => store.list(agentId));
    for (const [owner, id] of [
      ["a1", ids[0]],
      ["a1", ids[2]],
      ["a2", ids[2]],
      ["a1", "zz"],
    ] as const)
      call("db:routines.get", { ...A, ownerId: owner, routineId: id }, () => store.get(owner, id as string));
    call("db:routines.getRecord", { ...A, ownerId: "a1", routineId: ids[0] }, () =>
      store.getRecord("a1", ids[0] as string),
    );
    call("db:routines.listRecords", { ...A, ownerId: "a1" }, () => store.listRecords("a1"));

    // A webhook-only routine written the way saveRecord leaves it (no schedule trigger).
    recorder.sql(
      "INSERT INTO projection_agent_routines (routine_id, agent_id, name, instruction, active, timezone, limit_policy, missed_policy, run_in, created_at, updated_at, last_event_sequence) VALUES ('w1', 'a1', 'Hook', 'On event', 1, 'UTC', 'wait', 'skip', 'chat', ?, ?, 0)",
      at("07:00:00"),
      at("07:00:00"),
    );
    recorder.sql(
      "INSERT INTO projection_routine_webhooks (routine_id, route_id, event_type, filters_json, secret_ciphertext, url, created_at, updated_at, last_event_sequence) VALUES ('w1', 'route1', 'push', '[{\"pointer\":\"/a\",\"value\":1}]', 'sealed', 'https://hooks.example/route1', ?, ?, 0)",
      at("07:00:00"),
      at("07:00:00"),
    );
    call("db:routines.getRecord", { ...A, ownerId: "a1", routineId: "w1" }, () => store.getRecord("a1", "w1"));
    call("db:routines.get", { ...A, ownerId: "a1", routineId: "w1" }, () => store.get("a1", "w1"));
    call("db:routines.listRecords", { ...A, ownerId: "a1" }, () => store.listRecords("a1"));

    // Updates: rename, schedule change, pause, reactivate.
    const update = (time: string, input: Record<string, unknown>, extra: Record<string, unknown>) => {
      now = tick(time);
      const { agentId, ...fields } = input;
      const routine = store.update(input as never, new Date(now));
      const suffix = lastSuffix();
      recorder.steps.push({
        kind: "call",
        method: "db:routines.update",
        params: {
          ...A,
          ownerId: agentId,
          routineId: routine.id,
          now,
          commandSuffix: suffix,
          name: routine.name,
          instruction: routine.instruction,
          active: routine.active,
          limitPolicy: routine.limitPolicy,
          missedPolicy: routine.missedPolicy,
          ...(fields.runIn ? { runIn: fields.runIn } : {}),
          ...(fields.schedule ? { schedule: routine.trigger.schedule, triggerId: routine.trigger.id } : {}),
          payload: { ...fields, ownerId: agentId },
          ...extra,
        },
        result: json(ownedShape(routine)),
      });
    };
    update("08:10:00", { agentId: "a1", routineId: ids[0], name: "Morning two", runIn: "chat" }, {});
    update("08:20:00", { agentId: "a1", routineId: ids[0], schedule: { kind: "weekdays", time: "07:15" } }, {});
    update("08:30:00", { agentId: "a1", routineId: ids[1], active: false }, {});
    update("08:40:00", { agentId: "a1", routineId: ids[1], active: true }, { reactivating: true });
    dump();

    // Due and next due.
    call("db:routines.nextDueAt", { ...A, excluded: [] }, () => store.nextDueAt());
    call("db:routines.nextDueAt", { ...A, excluded: ["a1"] }, () => store.nextDueAt(new Set(["a1"])));
    call("db:routines.nextDueAt", { ...A, excluded: ["a1", "a2"] }, () => store.nextDueAt(new Set(["a1", "a2"])));
    for (const [time, day, excluded] of [
      ["08:50:00", "01", []],
      ["09:00:00", "02", []],
      ["09:00:00", "02", ["a1"]],
      ["12:00:00", "21", []],
    ] as const) {
      now = tick(time, day);
      call("db:routines.due", { ...A, now, excluded }, () => store.due(new Date(now), new Set(excluded)));
    }

    // Scheduled and manual runs, delivery handles and statuses.
    const routineOf = (id: string, owner: string, name: string, instruction: string) => ({
      id,
      ownerId: owner,
      name,
      instruction,
    });
    const run = (
      time: string,
      day: string,
      routine: { id: string; agentId: string; name: string; instruction: string },
      triggerId: string | null,
      start: string,
      scheduledFor: string,
    ) => {
      now = tick(time, day);
      const created = store.createRun(routine, triggerId, start as never, scheduledFor);
      const row = database.connection
        .prepare("SELECT run_id FROM projection_routine_runs ORDER BY rowid DESC LIMIT 1")
        .get() as { run_id: string };
      recorder.steps.push({
        kind: "call",
        method: "db:routines.createRun",
        params: {
          ...A,
          routine: routineOf(routine.id, routine.agentId, routine.name, routine.instruction),
          triggerId,
          start,
          scheduledFor,
          runId: row.run_id,
          commandSuffix: triggerId ? "unused" : lastSuffix(),
          now,
        },
        result: json(ownedShape(created)),
      });
      return created;
    };
    const live1 = store.get("a1", ids[0] as string) as never as {
      id: string;
      agentId: string;
      name: string;
      instruction: string;
      trigger: { id: string };
    };
    const run1 = run("09:05:00", "02", live1, live1.trigger.id, "scheduled", at("07:15:00", "02")) as unknown as {
      id: string;
    };
    run("09:05:30", "02", live1, live1.trigger.id, "scheduled", at("07:15:00", "02"));
    const run2 = run("09:06:00", "02", live1, null, "test", at("09:06:00", "02")) as unknown as { id: string };
    const run3 = run("09:07:00", "02", live1, null, "webhook", at("09:07:00", "02")) as unknown as { id: string };
    const mutate = (method: string, params: Record<string, unknown>, action: () => unknown) => {
      const result = call(method, { ...A, ...params, commandSuffix: "?", now }, action);
      const last = recorder.steps[recorder.steps.length - 1];
      if (last?.kind === "call") last.params.commandSuffix = lastSuffix();
      return result;
    };
    now = tick("09:10:00", "02");
    mutate("db:routines.attachHandle", { runId: run1.id, handleId: "d1" }, () => store.attachDelivery(run1.id, "d1"));
    now = tick("09:11:00", "02");
    mutate("db:routines.updateRunStatus", { runId: run1.id, status: "running", error: null }, () =>
      store.updateRunStatus(run1.id, "running"),
    );
    now = tick("09:12:00", "02");
    mutate("db:routines.updateRunStatus", { runId: run1.id, status: "running", error: null }, () =>
      store.updateRunStatus(run1.id, "running"),
    );
    now = tick("09:13:00", "02");
    mutate("db:routines.updateRunStatus", { runId: run2.id, status: "failed", error: "boom" }, () =>
      store.updateRunStatus(run2.id, "failed", "boom"),
    );
    mutate("db:routines.updateRunStatus", { runId: "gone", status: "failed", error: "x" }, () =>
      store.updateRunStatus("gone", "failed", "x"),
    );
    for (const id of [run1.id, run3.id]) call("db:routines.run", { ...A, runId: id }, () => store.run(id));
    call("db:routines.run", { ...A, runId: "none" }, () => store.run("none"));
    call("db:routines.runForHandle", { ...A, handleId: "d1" }, () => store.runForDelivery("d1"));
    call("db:routines.runForHandle", { ...A, handleId: "nope" }, () => store.runForDelivery("nope"));
    call("db:routines.activeRuns", { ...A, ownerId: "a1", routineId: ids[0] }, () =>
      store.activeRuns("a1", ids[0] as string),
    );
    call("db:routines.listRuns", { ...A, ownerId: "a1", routineId: ids[0], limit: 50, withSkipped: false }, () =>
      store.listRuns("a1", ids[0] as string),
    );
    call("db:routines.listRuns", { ...A, ownerId: "a1", routineId: ids[0], limit: 2, withSkipped: true }, () =>
      store.listRuns("a1", ids[0] as string, 2, true),
    );
    call("db:routines.listRuns", { ...A, ownerId: "a1", routineId: ids[0], limit: 0, withSkipped: false }, () =>
      store.listRuns("a1", ids[0] as string, 0),
    );
    call("db:routines.pendingRuns", { ...A }, () => store.pendingRuns());
    dump();

    // Advance, complete, pause by run.
    const t2 = (store.get("a1", ids[1] as string) as unknown as { trigger: { id: string } }).trigger.id;
    now = tick("09:20:00", "02");
    call(
      "db:routines.advanceTrigger",
      { ...A, routineId: ids[1], triggerId: t2, nextRunAt: at("12:30:00", "02"), now },
      () => store.advanceTrigger(ids[1] as string, t2, at("12:30:00", "02")) ?? null,
    );
    call(
      "db:routines.advanceTrigger",
      { ...A, routineId: ids[1], triggerId: t2, nextRunAt: at("12:30:00", "02"), now },
      () => store.advanceTrigger(ids[1] as string, t2, at("12:30:00", "02")) ?? null,
    );
    call(
      "db:routines.advanceTrigger",
      { ...A, routineId: ids[1], triggerId: "none", nextRunAt: at("12:30:00", "02"), now },
      () => null,
    );
    const t3 = (store.get("a2", ids[2] as string) as unknown as { trigger: { id: string } }).trigger.id;
    now = tick("09:30:00", "02");
    call(
      "db:routines.completeTrigger",
      { ...A, routineId: ids[2], triggerId: t3, now },
      () => store.completeTrigger(ids[2] as string, t3, new Date(now)) ?? null,
    );
    now = tick("09:31:00", "02");
    mutate(
      "db:routines.markPausedByRun",
      { routineId: ids[2], scheduledFor: at("10:00:00", "20") },
      () => store.markPausedByRun(ids[2] as string, { scheduledFor: at("10:00:00", "20") }) ?? null,
    );
    call("db:routines.get", { ...A, ownerId: "a2", routineId: ids[2] }, () => store.get("a2", ids[2] as string));
    call("db:routines.nextDueAt", { ...A, excluded: [] }, () => store.nextDueAt());
    dump();

    // Skipped occurrences: a new skipped row, then the same row extended.
    const skip = (time: string, day: string, due: string, scheduledFor: string, nextRunAt: string, reason: string) => {
      now = tick(time, day);
      const routine = store.get("a1", ids[1] as string) as unknown as Record<string, unknown>;
      const before = (
        database.connection.prepare("SELECT COUNT(*) AS n FROM projection_routine_runs").get() as { n: number }
      ).n;
      let error: string | null = null;
      try {
        store.skipOccurrences(routine as never, new Date(due), new Date(scheduledFor), new Date(nextRunAt), reason);
      } catch (caught) {
        error = (caught as Error).message;
      }
      const row = database.connection
        .prepare("SELECT run_id FROM projection_routine_runs ORDER BY rowid DESC LIMIT 1")
        .get() as { run_id: string } | undefined;
      const grew =
        (database.connection.prepare("SELECT COUNT(*) AS n FROM projection_routine_runs").get() as { n: number }).n >
        before;
      recorder.steps.push({
        kind: "call",
        method: "db:routines.skipOccurrences",
        params: {
          ...A,
          routine: ownedShape(routine),
          due,
          scheduledFor,
          nextRunAt,
          reason,
          runId: grew ? row?.run_id : "unused",
          now,
        },
        result: error ? { error } : "<ignore>",
      });
    };
    skip(
      "10:00:00",
      "03",
      at("04:30:00", "03"),
      at("07:30:00", "03"),
      at("08:30:00", "03"),
      "Waiting for the previous run",
    );
    skip(
      "11:00:00",
      "03",
      at("08:30:00", "03"),
      at("09:30:00", "03"),
      at("10:30:00", "03"),
      "Waiting for the previous run",
    );
    skip("12:00:00", "03", at("10:30:00", "03"), at("10:30:00", "03"), at("11:30:00", "03"), "Different reason");
    dump();
    const latest = database.connection
      .prepare(
        "SELECT run_id, created_at FROM projection_routine_runs WHERE missed_count IS NOT NULL ORDER BY created_at DESC, run_id DESC LIMIT 1",
      )
      .get() as { run_id: string; created_at: string };
    call(
      "db:routines.skippedBefore",
      { ...A, ownerId: "a1", routineId: ids[1], runId: "zzzz", createdAt: at("23:00:00", "09") },
      () =>
        store.skippedBefore({ agentId: "a1", routineId: ids[1], id: "zzzz", createdAt: at("23:00:00", "09") } as never),
    );
    void latest;

    // Delete removes the routine, its triggers, runs, revokes webhooks and forgets receipts.
    recorder.sql(
      "INSERT INTO projection_routine_webhooks (routine_id, route_id, event_type, filters_json, secret_ciphertext, url, created_at, updated_at, last_event_sequence) VALUES ('w1', 'route1', 'push', '[]', 'sealed', NULL, ?, ?, 0) ON CONFLICT(routine_id) DO NOTHING",
      at("07:00:00"),
      at("07:00:00"),
    );
    recorder.sql(
      "INSERT INTO projection_webhook_receipts (receipt_id, owner_kind, routine_id, delivery_id, event_type, status, reason, run_id, received_at) VALUES ('rc1', 'agent', 'w1', 'dl1', 'push', 'ignored', 'filter', NULL, ?)",
      at("07:30:00"),
    );
    now = tick("13:00:00", "03");
    const del = (owner: string, id: string) => {
      let error: string | null = null;
      try {
        store.delete(owner, id);
      } catch (caught) {
        error = (caught as Error).message;
      }
      recorder.steps.push({
        kind: "call",
        method: "db:routines.delete",
        params: { ...A, ownerId: owner, routineId: id, commandSuffix: error ? "x" : lastSuffix(), now },
        result: error ? { error } : "<ignore>",
      });
    };
    del("a1", "w1");
    del("a1", ids[1] as string);
    del("a1", "missing");
    dump();

    // Channel routines: the same store on the channel tables.
    now = tick("14:00:00", "03");
    const cInput = {
      channelId: "c1",
      name: "Standup",
      instruction: "Summarize",
      active: true,
      timezone: "UTC",
      schedule: { kind: "daily", time: "15:00" },
    };
    const channelRoutine = channels.create(cInput as never, new Date(now));
    recorder.steps.push({
      kind: "call",
      method: "db:routines.create",
      params: {
        ...C,
        ownerId: "c1",
        routineId: channelRoutine.id,
        triggerId: channelRoutine.trigger.id,
        now,
        name: cInput.name,
        instruction: cInput.instruction,
        active: true,
        timezone: "UTC",
        schedule: channelRoutine.trigger.schedule,
        limitPolicy: channelRoutine.limitPolicy,
        missedPolicy: channelRoutine.missedPolicy,
        payload: {
          name: cInput.name,
          instruction: cInput.instruction,
          active: true,
          timezone: "UTC",
          schedule: cInput.schedule,
          ownerId: "c1",
        },
      },
      result: json(ownedShape(channelRoutine)),
    });
    call("db:routines.list", { ...C, ownerId: "c1" }, () => channels.list("c1"));
    now = tick("15:00:00", "04");
    call("db:routines.due", { ...C, now, excluded: [] }, () => channels.due(new Date(now)));
    const channelRun = channels.createRun(
      {
        id: channelRoutine.id,
        channelId: "c1",
        name: channelRoutine.name,
        instruction: channelRoutine.instruction,
      } as never,
      channelRoutine.trigger.id,
      "scheduled",
      at("15:00:00", "04"),
    );
    const channelRunRow = database.connection
      .prepare("SELECT run_id FROM projection_channel_routine_runs LIMIT 1")
      .get() as { run_id: string };
    recorder.steps.push({
      kind: "call",
      method: "db:routines.createRun",
      params: {
        ...C,
        routine: {
          id: channelRoutine.id,
          ownerId: "c1",
          name: channelRoutine.name,
          instruction: channelRoutine.instruction,
        },
        triggerId: channelRoutine.trigger.id,
        start: "scheduled",
        scheduledFor: at("15:00:00", "04"),
        runId: channelRunRow.run_id,
        commandSuffix: "unused",
        now,
      },
      result: json(ownedShape(channelRun)),
    });
    now = tick("15:01:00", "04");
    mutate("db:routines.attachHandle", { kind: "channel", runId: channelRunRow.run_id, handleId: "msg1" }, () =>
      channels.attachRequest(channelRunRow.run_id, "msg1"),
    );
    call("db:routines.activeRuns", { ...C, ownerId: "c1", routineId: channelRoutine.id }, () =>
      channels.activeRuns("c1", channelRoutine.id),
    );
    call("db:routines.nextDueAt", { ...C, excluded: [] }, () => channels.nextDueAt());
    dump();
    return { name: "routines", steps: recorder.steps };
  } finally {
    vi.useRealTimers();
    close();
  }
}

async function routineWebhooksScenario(): Promise<Scenario> {
  const { database, close } = await open();
  vi.useFakeTimers({ toFake: ["Date"] });
  try {
    const recorder = new Recorder(database);
    const at = (time: string, day = "01") => `2026-10-${day}T${time}.000Z`;
    const tick = (time: string, day = "01") => {
      vi.setSystemTime(new Date(at(time, day)));
      return at(time, day);
    };
    const store = new AgentRoutineStore(database);
    const a1 = agent("a1", "Alpha", { threadId: "th1" });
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
    const dump = () =>
      recorder.dump({
        ...ROUTINE_TABLES_DUMP,
        projection_webhook_receipts:
          "SELECT receipt_id, owner_kind, routine_id, delivery_id, event_type, status, reason, run_id, received_at FROM projection_webhook_receipts ORDER BY receipt_id",
      });
    const one = (sql: string, ...args: (string | number)[]) =>
      database.connection.prepare(sql).get(...args) as Record<string, string> | undefined;
    const lastSuffix = () => {
      const row = database.connection
        .prepare("SELECT command_id FROM orchestration_events ORDER BY sequence DESC LIMIT 1")
        .get() as { command_id: string };
      return row.command_id.slice(row.command_id.lastIndexOf(":") + 1);
    };
    type Trigger =
      | { kind: "schedule"; schedule: unknown }
      | { kind: "webhook"; eventType: string | null; filters: unknown[]; secretCiphertext: string | null };
    const save = (
      time: string,
      routineId: string | undefined,
      input: Record<string, unknown> & { trigger: Trigger },
    ) => {
      const now = tick(time);
      type Saved = {
        id: string;
        limitPolicy: string;
        missedPolicy: string;
        runIn?: string;
        trigger: { schedule?: unknown };
      };
      const attempt = (): Saved | string => {
        try {
          return store.saveRecord("a1", routineId, input as never, new Date(now)) as unknown as Saved;
        } catch (caught) {
          return (caught as Error).message;
        }
      };
      const saved = attempt();
      if (typeof saved === "string") return saved;
      const record = saved;
      const trigger = input.trigger;
      const eventTrigger =
        trigger.kind === "schedule"
          ? { kind: "schedule", schedule: record.trigger.schedule }
          : { kind: "webhook", eventType: trigger.eventType, filters: trigger.filters };
      const webhook = one("SELECT route_id FROM projection_routine_webhooks WHERE routine_id = ?", record.id);
      const schedule = one("SELECT trigger_id FROM projection_routine_triggers WHERE routine_id = ?", record.id);
      recorder.steps.push({
        kind: "call",
        method: "db:routines.save",
        params: {
          kind: "agent",
          ownerId: "a1",
          routineId: record.id,
          now,
          commandSuffix: lastSuffix(),
          triggerId: schedule?.trigger_id ?? "unused",
          routeId: webhook?.route_id ?? "unused",
          name: input.name,
          instruction: input.instruction,
          active: input.active,
          timezone: input.timezone,
          limitPolicy: record.limitPolicy,
          missedPolicy: record.missedPolicy,
          runIn: record.runIn,
          trigger: trigger.kind === "schedule" ? { kind: "schedule", schedule: record.trigger.schedule } : trigger,
          payload: {
            ownerId: "a1",
            name: input.name,
            instruction: input.instruction,
            active: input.active,
            timezone: input.timezone,
            limitPolicy: record.limitPolicy,
            missedPolicy: record.missedPolicy,
            runIn: record.runIn,
            trigger: eventTrigger,
          },
        },
        result: json(record),
      });
      return record.id as string;
    };
    const hook = {
      eventType: "push",
      filters: [{ pointer: "/repo/name", value: "codebot" }],
      secretCiphertext: "sealed-1",
    };
    const base = { name: "On push", instruction: "Review the push", active: true, timezone: "UTC" };
    const id = save("08:00:00", undefined, { ...base, trigger: { kind: "webhook", ...hook } }) as string;
    dump();
    save("08:01:00", id, {
      ...base,
      name: "On push 2",
      trigger: { kind: "webhook", eventType: null, filters: [], secretCiphertext: null },
    });
    save("08:02:00", id, { ...base, trigger: { kind: "webhook", ...hook, secretCiphertext: "sealed-2" } });
    save("08:03:00", "nope", { ...base, trigger: { kind: "webhook", ...hook } });
    save("08:04:00", id, { ...base, name: "", trigger: { kind: "webhook", ...hook } });
    dump();

    let n = 0;
    const receive = (time: string, day: string, routineId: string, event: Record<string, unknown>, owner = "a1") => {
      const now = tick(time, day);
      n += 1;
      const receiptBefore = one(
        "SELECT receipt_id FROM projection_webhook_receipts ORDER BY rowid DESC LIMIT 1",
      )?.receipt_id;
      const runs = (one("SELECT COUNT(*) AS n FROM projection_routine_runs") as unknown as { n: number }).n;
      let result: unknown;
      try {
        result = json(ownedShape(store.receiveWebhook(owner, routineId, event as never)));
      } catch (caught) {
        result = { error: (caught as Error).message };
      }
      const receipt = one("SELECT receipt_id FROM projection_webhook_receipts ORDER BY rowid DESC LIMIT 1");
      const run = one("SELECT run_id FROM projection_routine_runs ORDER BY rowid DESC LIMIT 1");
      const started = (result as { kind?: string }).kind === "started";
      const newReceipts = receipt?.receipt_id !== receiptBefore;
      recorder.steps.push({
        kind: "call",
        method: "db:routines.receiveWebhook",
        params: {
          kind: "agent",
          ownerId: owner,
          routineId,
          event,
          now,
          receiptId: newReceipts ? receipt?.receipt_id : "unused",
          runId:
            started && (one("SELECT COUNT(*) AS n FROM projection_routine_runs") as unknown as { n: number }).n > runs
              ? run?.run_id
              : "unused",
          commandSuffix: started ? lastSuffix() : "unused",
        },
        result,
      });
    };
    const ev = (deliveryId: string, eventType: string, data: unknown, receivedAt: string) => ({
      deliveryId,
      eventType,
      data,
      occurredAt: receivedAt,
      receivedAt,
    });
    receive("09:00:00", "01", id, ev("d1", "push", { repo: { name: "codebot" }, text: "héllo ✓" }, at("09:00:00")));
    receive("09:01:00", "01", id, ev("d1", "push", { repo: { name: "codebot" } }, at("09:01:00")));
    receive("09:02:00", "01", id, ev("d2", "issue", { repo: { name: "codebot" } }, at("09:02:00")));
    receive("09:03:00", "01", id, ev("d3", "push", { repo: { name: "other" } }, at("09:03:00")));
    receive(
      "09:04:00",
      "01",
      id,
      ev("d4", "push", { repo: { name: "codebot" }, big: "x".repeat(100_100) }, at("09:04:00")),
    );
    receive(
      "09:05:00",
      "01",
      id,
      ev("d5", "push", { repo: { name: "codebot" }, n: 1.5, list: [1, null, "a"] }, at("09:05:00")),
    );
    receive("09:06:00", "01", "unknown", ev("d6", "push", {}, at("09:06:00")));
    receive("09:07:00", "01", id, ev("d7", "push", {}, "not a date"));
    dump();
    // The receipt of d1 is older than seven days at this time: not a duplicate any more, and old receipts are removed.
    receive("10:00:00", "09", id, ev("d1", "push", { repo: { name: "codebot" } }, at("10:00:00", "09")));
    // A paused routine ignores events.
    save("10:05:00", id, { ...base, active: false, trigger: { kind: "webhook", ...hook } });
    receive("10:06:00", "09", id, ev("d8", "push", { repo: { name: "codebot" } }, at("10:06:00", "09")));
    dump();

    // Webhook routine becomes a schedule routine (route revoked, receipts kept), then back; schedule edits.
    save("11:00:00", id, { ...base, trigger: { kind: "schedule", schedule: { kind: "daily", time: "09:00" } } });
    dump();
    receive("11:01:00", "09", id, ev("d9", "push", {}, at("11:01:00", "09")));
    save("11:02:00", id, {
      ...base,
      active: false,
      trigger: { kind: "schedule", schedule: { kind: "daily", time: "09:00" } },
    });
    save("11:03:00", id, {
      ...base,
      active: true,
      trigger: { kind: "schedule", schedule: { kind: "daily", time: "09:00" } },
    });
    save("11:04:00", id, {
      ...base,
      active: true,
      trigger: { kind: "schedule", schedule: { kind: "hourly", minute: 5 } },
    });
    save("11:05:00", id, {
      ...base,
      active: true,
      trigger: { kind: "webhook", eventType: "release", filters: [], secretCiphertext: "sealed-3" },
    });
    save("11:06:00", undefined, {
      ...base,
      name: "Plain",
      trigger: { kind: "schedule", schedule: { kind: "weekdays", time: "07:30" } },
    });
    dump();
    return { name: "routine-webhooks", steps: recorder.steps };
  } finally {
    vi.useRealTimers();
    close();
  }
}

async function routineStartupScenario(): Promise<Scenario> {
  const { database, close } = await open();
  vi.useFakeTimers({ toFake: ["Date"] });
  try {
    const recorder = new Recorder(database);
    const at = (time: string, day = "01") => `2026-10-${day}T${time}.000Z`;
    const tick = (time: string, day = "01") => {
      vi.setSystemTime(new Date(at(time, day)));
      return at(time, day);
    };
    const store = new AgentRoutineStore(database);
    const a1 = agent("a1", "Alpha", { threadId: "th1" });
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
    const dump = () => recorder.dump(ROUTINE_TABLES_DUMP);
    const lastSuffix = () => {
      const row = database.connection
        .prepare("SELECT command_id FROM orchestration_events ORDER BY sequence DESC LIMIT 1")
        .get() as { command_id: string };
      return row.command_id.slice(row.command_id.lastIndexOf(":") + 1);
    };
    let now = tick("08:00:00");
    const make = (name: string, schedule: Record<string, unknown>, extra: Record<string, unknown> = {}) => {
      const routine = store.create(
        { agentId: "a1", name, instruction: `Do ${name}`, active: true, timezone: "UTC", schedule, ...extra } as never,
        new Date(now),
      );
      recorder.steps.push({
        kind: "call",
        method: "db:routines.create",
        params: {
          kind: "agent",
          ownerId: "a1",
          routineId: routine.id,
          triggerId: routine.trigger.id,
          now,
          name,
          instruction: `Do ${name}`,
          active: true,
          timezone: "UTC",
          schedule: routine.trigger.schedule,
          limitPolicy: routine.limitPolicy,
          missedPolicy: routine.missedPolicy,
          runIn: routine.runIn,
          payload: {
            name,
            instruction: `Do ${name}`,
            active: true,
            timezone: "UTC",
            schedule,
            ...extra,
            ownerId: "a1",
          },
        },
        result: json(ownedShape(routine)),
      });
      return routine;
    };
    const daily = make("daily", { kind: "daily", time: "09:00" });
    const hourly = make("hourly", { kind: "hourly", minute: 30 }, { missedPolicy: "run-once" });
    const once = make("once", { kind: "once", date: "2026-10-20", time: "10:00" });
    const onceKeep = make("once-keep", { kind: "once", date: "2026-10-21", time: "10:00" });
    const onceRan = make("once-ran", { kind: "once", date: "2026-10-22", time: "10:00" });
    const future = make("future", { kind: "weekdays", time: "10:00" });
    const held = make("held", { kind: "daily", time: "11:00" });
    const advanced = make("advanced", { kind: "daily", time: "12:00" });
    const setNext = (routine: { trigger: { id: string } }, next: string) =>
      recorder.sql(
        "UPDATE projection_routine_triggers SET next_run_at = ? WHERE trigger_id = ?",
        next,
        routine.trigger.id,
      );
    setNext(daily, at("09:00:00", "01"));
    setNext(hourly, at("08:30:00", "01"));
    setNext(once, at("10:00:00", "20"));
    setNext(onceKeep, at("10:00:00", "21"));
    setNext(onceRan, at("10:00:00", "22"));
    setNext(future, at("10:00:00", "30"));
    setNext(held, at("11:00:00", "01"));
    setNext(advanced, at("12:00:00", "02"));
    recorder.sql("UPDATE projection_agent_routines SET missed_policy = 'run-once' WHERE routine_id = ?", onceKeep.id);
    // A scheduled run already exists for `onceRan` and for `advanced` (its next occurrence is after "now").
    recorder.sql(
      "INSERT INTO projection_routine_runs (run_id, routine_id, agent_id, trigger_id, run_kind, scheduled_for, routine_name, instruction, status, created_at, updated_at, last_event_sequence) VALUES ('seed-ran', ?, 'a1', ?, 'scheduled', ?, 'once-ran', 'x', 'succeeded', ?, ?, 0)",
      onceRan.id,
      onceRan.trigger.id,
      at("10:00:00", "22"),
      at("10:00:00", "22"),
      at("10:00:00", "22"),
    );
    recorder.sql(
      "INSERT INTO projection_routine_runs (run_id, routine_id, agent_id, trigger_id, run_kind, scheduled_for, routine_name, instruction, status, created_at, updated_at, last_event_sequence) VALUES ('seed-adv', ?, 'a1', ?, 'scheduled', ?, 'advanced', 'x', 'succeeded', ?, ?, 0)",
      advanced.id,
      advanced.trigger.id,
      at("12:00:00", "02"),
      at("12:00:00", "02"),
      at("12:00:00", "02"),
    );
    dump();
    now = tick("15:00:00", "24");
    const before = (
      database.connection.prepare("SELECT COUNT(*) AS n FROM projection_routine_runs").get() as { n: number }
    ).n;
    const heldWindow = { since: new Date(at("10:00:00", "01")), until: new Date(at("12:00:00", "01")) };
    store.skipMissed(new Date(now), heldWindow);
    const created = (
      database.connection
        .prepare("SELECT run_id FROM projection_routine_runs ORDER BY rowid DESC LIMIT ?")
        .all(
          (database.connection.prepare("SELECT COUNT(*) AS n FROM projection_routine_runs").get() as { n: number }).n -
            before,
        ) as { run_id: string }[]
    )
      .map((row) => row.run_id)
      .reverse();
    recorder.steps.push({
      kind: "call",
      method: "db:routines.skipMissed",
      params: {
        kind: "agent",
        now,
        held: { since: heldWindow.since.toISOString(), until: heldWindow.until.toISOString() },
        runIds: [...created, "unused", "unused"],
      },
      result: "<ignore>",
    });
    dump();
    // Run again with nothing left to do, then with no held window.
    now = tick("15:05:00", "24");
    const countRuns = () =>
      (database.connection.prepare("SELECT COUNT(*) AS n FROM projection_routine_runs").get() as { n: number }).n;
    const countBefore = countRuns();
    store.skipMissed(new Date(now));
    const second = (
      database.connection
        .prepare("SELECT run_id FROM projection_routine_runs ORDER BY rowid DESC LIMIT ?")
        .all(countRuns() - countBefore) as { run_id: string }[]
    )
      .map((row) => row.run_id)
      .reverse();
    recorder.steps.push({
      kind: "call",
      method: "db:routines.skipMissed",
      params: { kind: "agent", now, runIds: [...second, "unused"] },
      result: "<ignore>",
    });
    dump();

    // Imported runs.
    now = tick("16:00:00", "24");
    const runs = [
      {
        kind: "scheduled",
        scheduledFor: at("09:00:00", "20"),
        routineName: "daily",
        instruction: "Do daily",
        status: "succeeded",
        error: null,
        createdAt: at("09:00:00", "20"),
        updatedAt: at("09:01:00", "20"),
      },
      {
        kind: "manual",
        source: "test",
        scheduledFor: at("09:30:00", "20"),
        routineName: "daily",
        instruction: "Do daily",
        status: "failed",
        error: "boom",
        createdAt: at("09:30:00", "20"),
        updatedAt: at("09:31:00", "20"),
      },
      {
        kind: "scheduled",
        scheduledFor: at("10:00:00", "20"),
        routineName: "daily",
        instruction: "Do daily",
        status: "cancelled",
        error: null,
        missed: { count: 3, until: at("12:00:00", "20") },
        createdAt: at("12:00:00", "20"),
        updatedAt: at("12:00:00", "20"),
      },
    ];
    const ids = store.importRuns("a1", daily.id, runs as never);
    recorder.steps.push({
      kind: "call",
      method: "db:routines.importRuns",
      params: {
        kind: "agent",
        ownerId: "a1",
        routineId: daily.id,
        runs,
        runIds: ids,
        commandSuffix: lastSuffix(),
        now,
      },
      result: json(ids),
    });
    const none = store.importRuns("a1", daily.id, []);
    recorder.steps.push({
      kind: "call",
      method: "db:routines.importRuns",
      params: { kind: "agent", ownerId: "a1", routineId: daily.id, runs: [], runIds: [], commandSuffix: "x", now },
      result: json(none),
    });
    recorder.steps.push({
      kind: "call",
      method: "db:routines.listRuns",
      params: { kind: "agent", ownerId: "a1", routineId: daily.id, limit: 50, withSkipped: true },
      result: json(ownedShape(store.listRuns("a1", daily.id, 50, true))),
    });
    dump();
    return { name: "routine-startup", steps: recorder.steps };
  } finally {
    vi.useRealTimers();
    close();
  }
}

async function routineExtrasScenario(): Promise<Scenario> {
  const { database, close } = await open();
  vi.useFakeTimers({ toFake: ["Date"] });
  try {
    const recorder = new Recorder(database);
    const at = (time: string, day = "01") => `2026-10-${day}T${time}.000Z`;
    const tick = (time: string, day = "01") => {
      vi.setSystemTime(new Date(at(time, day)));
      return at(time, day);
    };
    const store = new AgentRoutineStore(database);
    const routes = new WebhookRouteStore(database);
    const channelStore = new ChannelStore(database);
    const agents = [agent("a1", "Alpha", { threadId: "th1" }), agent("a2", "Beta", { threadId: "th2" })];
    recorder.callEffect(
      "db:roster.replace",
      {
        commandId: "roster:1",
        agentsJson: agents.map((a) => JSON.stringify(a)),
        eventType: "agents.synced",
        payloadJson: JSON.stringify({ agents }),
      },
      () => database.replaceAgents("roster:1", agents as never, "agents.synced"),
    );
    const created = at("08:00:00");
    const routine = (id: string, agentId: string, active: number) =>
      recorder.sql(
        "INSERT INTO projection_agent_routines (routine_id, agent_id, name, instruction, active, timezone, created_at, updated_at, last_event_sequence) VALUES (?, ?, ?, 'Do it', ?, 'UTC', ?, ?, 0)",
        id,
        agentId,
        `name-${id}`,
        active,
        created,
        created,
      );
    const trigger = (id: string, routineId: string, table = "projection_routine_triggers") =>
      recorder.sql(
        `INSERT INTO ${table} (trigger_id, routine_id, schedule_json, next_run_at, created_at, updated_at, last_event_sequence) VALUES (?, ?, '{"kind":"daily","time":"09:00"}', ?, ?, ?, 0)`,
        id,
        routineId,
        at("09:00:00", "02"),
        created,
        created,
      );
    const hook = (table: string, routineId: string, routeId: string, secret: string) =>
      recorder.sql(
        `INSERT INTO ${table} (routine_id, route_id, event_type, filters_json, secret_ciphertext, url, created_at, updated_at, last_event_sequence) VALUES (?, ?, 'push', '[]', ?, NULL, ?, ?, 0)`,
        routineId,
        routeId,
        secret,
        created,
        created,
      );
    const run = (
      id: string,
      routineId: string,
      agentId: string,
      status: string,
      handle: string | null,
      minute: string,
    ) =>
      recorder.sql(
        "INSERT INTO projection_routine_runs (run_id, routine_id, agent_id, trigger_id, run_kind, scheduled_for, routine_name, instruction, delivery_id, status, error, created_at, updated_at, last_event_sequence) VALUES (?, ?, ?, NULL, 'manual', ?, 'n', 'Do it', ?, ?, ?, ?, ?, 0)",
        id,
        routineId,
        agentId,
        at(`10:${minute}:00`),
        handle,
        status,
        status === "failed" ? "boom" : null,
        at(`10:${minute}:00`),
        at(`10:${minute}:00`),
      );
    routine("r1", "a1", 1);
    routine("r2", "a1", 0);
    routine("r3", "a2", 1);
    routine("r4", "a1", 1);
    trigger("t1", "r1");
    trigger("t3", "r3");
    hook("projection_routine_webhooks", "r1", "route-1", "sealed-1");
    hook("projection_routine_webhooks", "r3", "route-3", "sealed-3");
    run("run1", "r1", "a1", "queued", null, "01");
    run("run2", "r1", "a1", "running", "d1", "02");
    run("run3", "r1", "a1", "failed", "d2", "03");
    run("run4", "r2", "a1", "queued", "d3", "04");
    run("run5", "r3", "a2", "needs-attention", "d4", "05");
    run("run6", "r3", "a2", "succeeded", "d5", "06");
    run("run7", "r3", "a2", "failed", "d6", "07");
    // Channels: c1 is deleted below, c2 must stay untouched.
    for (const channel of ["c1", "c2"]) {
      recorder.sql("INSERT INTO projection_channels (channel_id, channel_json) VALUES (?, '{}')", channel);
      recorder.sql(
        "INSERT INTO projection_threads (thread_id, agent_id, title, active_turn_id, created_at, updated_at, last_event_sequence) VALUES (?, 'a1', 'Channel thread', NULL, ?, ?, 0)",
        `th-${channel}`,
        created,
        created,
      );
      recorder.sql(
        "INSERT INTO projection_channel_contexts (channel_id, agent_id, thread_id) VALUES (?, 'a1', ?)",
        channel,
        `th-${channel}`,
      );
      recorder.sql(
        "INSERT INTO projection_channel_messages (channel_id, message_id, sequence, message_json) VALUES (?, 'm1', 1, '{}')",
        channel,
      );
      recorder.sql(
        "INSERT INTO projection_channel_memories (memory_id, channel_id, text, normalized_text, origin, source_turn_id, created_at, updated_at, last_event_sequence) VALUES (?, ?, 'x', 'x', 'manual', NULL, ?, ?, 0)",
        `cm-${channel}`,
        channel,
        created,
        created,
      );
      recorder.sql(
        "INSERT INTO projection_channel_routines (routine_id, channel_id, name, instruction, active, timezone, created_at, updated_at, last_event_sequence) VALUES (?, ?, 'cr', 'Do it', 1, 'UTC', ?, ?, 0)",
        `cr-${channel}`,
        channel,
        created,
        created,
      );
      trigger(`ct-${channel}`, `cr-${channel}`, "projection_channel_routine_triggers");
      hook("projection_channel_routine_webhooks", `cr-${channel}`, `route-${channel}`, `sealed-${channel}`);
      recorder.sql(
        "INSERT INTO projection_channel_routine_runs (run_id, routine_id, channel_id, trigger_id, run_kind, scheduled_for, routine_name, instruction, request_message_id, status, error, created_at, updated_at, last_event_sequence) VALUES (?, ?, ?, NULL, 'manual', ?, 'cr', 'Do it', NULL, 'queued', NULL, ?, ?, 0)",
        `crun-${channel}`,
        `cr-${channel}`,
        channel,
        at("11:00:00"),
        created,
        created,
      );
      recorder.sql(
        "INSERT INTO projection_webhook_receipts (receipt_id, owner_kind, routine_id, delivery_id, event_type, status, reason, run_id, received_at) VALUES (?, 'channel', ?, 'dc1', 'push', 'started', NULL, ?, ?)",
        `rc-${channel}`,
        `cr-${channel}`,
        `crun-${channel}`,
        at("11:00:00"),
      );
      const events: [string, string, string, string][] = [
        ["channel", channel, "channel.created", "{}"],
        ["channel-routine", `cr-${channel}`, "channel-routine.created", `{"ownerId":"${channel}"}`],
        ["channel-routine-run", `cr-${channel}`, "channel-routine.run-created", `{"ownerId":"${channel}"}`],
        ["channel-memory", `cm-${channel}`, "channel-memory.created", "{}"],
        ["thread", `th-${channel}`, "thread.created", "{}"],
      ];
      for (const [index, [type, id, event, payload]] of events.entries()) {
        const command = `seed:${channel}:${index}`;
        recorder.sql(
          "INSERT INTO orchestration_events (event_id, command_id, aggregate_type, aggregate_id, event_type, occurred_at, payload_json) VALUES (?, ?, ?, ?, ?, ?, ?)",
          `ev-${command}`,
          command,
          type,
          id,
          event,
          created,
          payload,
        );
        recorder.sql(
          "INSERT INTO orchestration_command_receipts (command_id, accepted_at, first_sequence, last_sequence, result_json) VALUES (?, ?, 1, 1, '{}')",
          command,
          created,
        );
      }
    }
    recorder.sql(
      "INSERT INTO projection_webhook_receipts (receipt_id, owner_kind, routine_id, delivery_id, event_type, status, reason, run_id, received_at) VALUES ('ra1', 'agent', 'r1', 'x1', 'push', 'started', NULL, 'run2', ?)",
      at("10:00:00"),
    );
    recorder.sql(
      "INSERT INTO projection_webhook_receipts (receipt_id, owner_kind, routine_id, delivery_id, event_type, status, reason, run_id, received_at) VALUES ('ra2', 'agent', 'r1', 'x2', 'issue', 'ignored', 'event-type', NULL, ?)",
      at("10:05:00"),
    );
    recorder.sql(
      "INSERT INTO projection_webhook_receipts (receipt_id, owner_kind, routine_id, delivery_id, event_type, status, reason, run_id, received_at) VALUES ('ra3', 'agent', 'r1', 'x3', 'push', 'ignored', 'filter', NULL, ?)",
      at("10:05:00"),
    );
    recorder.sql(
      "INSERT INTO projection_webhook_route_revocations (route_id, created_at) VALUES ('old-2', ?)",
      at("09:00:00"),
    );
    recorder.sql(
      "INSERT INTO projection_webhook_route_revocations (route_id, created_at) VALUES ('old-1', ?)",
      at("09:00:00"),
    );
    recorder.sql(
      "INSERT INTO projection_webhook_route_revocations (route_id, created_at) VALUES ('old-0', ?)",
      at("08:00:00"),
    );
    const dump = () =>
      recorder.dump({
        ...ROUTINE_TABLES_DUMP,
        projection_webhook_receipts:
          "SELECT receipt_id, owner_kind, routine_id, delivery_id, event_type, status, reason, run_id, received_at FROM projection_webhook_receipts ORDER BY receipt_id",
        projection_channels: "SELECT channel_id, channel_json FROM projection_channels ORDER BY channel_id",
        projection_channel_contexts:
          "SELECT channel_id, agent_id, thread_id FROM projection_channel_contexts ORDER BY channel_id",
        projection_channel_memories: "SELECT memory_id, channel_id FROM projection_channel_memories ORDER BY memory_id",
        projection_channel_messages:
          "SELECT channel_id, message_id FROM projection_channel_messages ORDER BY channel_id, message_id",
        projection_threads: "SELECT thread_id, agent_id, title FROM projection_threads ORDER BY thread_id",
        orchestration_command_receipts:
          "SELECT command_id, result_json FROM orchestration_command_receipts ORDER BY command_id",
      });
    dump();
    const A = { kind: "agent" };
    const rows = store as unknown as {
      queuedRunRows(): unknown;
      openRunRows(owner: string): unknown;
      failedRunRowsForHandles(owner: string, handles: string[]): unknown;
      ownersWithOpenRuns(): unknown;
    };
    recorder.call("db:routines.queuedRuns", A, () => ownedShape(rows.queuedRunRows()));
    recorder.call("db:routines.openRuns", { ...A, ownerId: "a1" }, () => ownedShape(rows.openRunRows("a1")));
    recorder.call("db:routines.openRuns", { ...A, ownerId: "nobody" }, () => ownedShape(rows.openRunRows("nobody")));
    recorder.call("db:routines.failedRunsForHandles", { ...A, ownerId: "a1", handles: ["d1", "d2", "d3"] }, () =>
      ownedShape(rows.failedRunRowsForHandles("a1", ["d1", "d2", "d3"])),
    );
    recorder.call("db:routines.failedRunsForHandles", { ...A, ownerId: "a2", handles: ["d5", "d6"] }, () =>
      ownedShape(rows.failedRunRowsForHandles("a2", ["d5", "d6"])),
    );
    recorder.call("db:routines.failedRunsForHandles", { ...A, ownerId: "a1", handles: [] }, () =>
      ownedShape(rows.failedRunRowsForHandles("a1", [])),
    );
    recorder.call("db:routines.ownersWithOpenRuns", A, () => [...(rows.ownersWithOpenRuns() as string[])].sort());

    // Route store.
    recorder.call("db:routines.routeFind", { routeId: "route-1" }, () => routes.find("route-1"));
    recorder.call("db:routines.routeFind", { routeId: "route-c1" }, () => routes.find("route-c1"));
    recorder.call("db:routines.routeFind", { routeId: "missing" }, () => routes.find("missing"));
    recorder.call("db:routines.routeList", {}, () => routes.list());
    recorder.callEffect("db:routines.routeSetUrl", { routeId: "route-1", url: "https://relay.example/r1" }, () =>
      routes.setUrl("route-1", "https://relay.example/r1"),
    );
    recorder.callEffect("db:routines.routeSetUrl", { routeId: "route-c2", url: "https://relay.example/c2" }, () =>
      routes.setUrl("route-c2", "https://relay.example/c2"),
    );
    recorder.call("db:routines.routeFind", { routeId: "route-1" }, () => routes.find("route-1"));
    recorder.callEffect("db:routines.routeSetUrl", { routeId: "route-1", url: null }, () =>
      routes.setUrl("route-1", null),
    );
    let now = tick("12:00:00");
    const replaced = routes.replaceRouteId("route-3", new Date(now));
    recorder.steps.push({
      kind: "call",
      method: "db:routines.routeReplaceId",
      params: { routeId: "route-3", replacement: replaced, now },
      result: json(replaced),
    });
    recorder.call("db:routines.routeReplaceId", { routeId: "nothing", replacement: "unused", now }, () =>
      routes.replaceRouteId("nothing", new Date(now)),
    );
    const replacedChannel = routes.replaceRouteId("route-c2", new Date(now));
    recorder.steps.push({
      kind: "call",
      method: "db:routines.routeReplaceId",
      params: { routeId: "route-c2", replacement: replacedChannel, now },
      result: json(replacedChannel),
    });
    recorder.callEffect(
      "db:routines.routeRotateSecret",
      { kind: "agent", ownerId: "a1", routineId: "r1", secretCiphertext: "sealed-new", now },
      () => routes.rotateSecret({ kind: "agent", id: "a1" }, "r1", "sealed-new", new Date(now)),
    );
    recorder.callEffect(
      "db:routines.routeRotateSecret",
      { kind: "agent", ownerId: "a2", routineId: "r1", secretCiphertext: "stolen", now },
      () => routes.rotateSecret({ kind: "agent", id: "a2" }, "r1", "stolen", new Date(now)),
    );
    recorder.callEffect(
      "db:routines.routeRotateSecret",
      { kind: "channel", ownerId: "c2", routineId: "cr-c2", secretCiphertext: "sealed-c2-new", now },
      () => routes.rotateSecret({ kind: "channel", id: "c2" }, "cr-c2", "sealed-c2-new", new Date(now)),
    );
    recorder.call("db:routines.routeList", {}, () => routes.list());
    recorder.call("db:routines.routeHasWorkflow", { workflowId: "w1", nodeId: "n1" }, () =>
      routes.hasWorkflowRoute("w1", "n1"),
    );
    recorder.steps.push({
      kind: "call",
      method: "db:routines.routeRotateWorkflowSecret",
      params: { workflowId: "w1", nodeId: "n1", routeId: "unused", secretCiphertext: "x", now },
      result: json(routes.rotateWorkflowSecret("w1", "n1", "x", new Date(now))),
    });
    recorder.call("db:routines.routePendingRevocations", {}, () => routes.pendingRevocations());
    recorder.callEffect("db:routines.routeClearRevocation", { routeId: "old-1" }, () =>
      routes.clearRevocation("old-1"),
    );
    recorder.callEffect("db:routines.routeClearRevocation", { routeId: "never" }, () =>
      routes.clearRevocation("never"),
    );
    recorder.call("db:routines.routePendingRevocations", {}, () => routes.pendingRevocations());
    for (const [kind, id, limit] of [
      ["agent", "r1", 50],
      ["agent", "r1", 2],
      ["agent", "r1", 1],
      ["channel", "cr-c1", 10],
      ["agent", "none", 10],
    ] as const) {
      recorder.call("db:routines.routeListReceipts", { ownerKind: kind, routineId: id, limit }, () =>
        routes.listReceipts(kind, id, limit),
      );
    }
    dump();

    // Hidden-agent pause: once, then a no-op.
    now = tick("13:00:00");
    recorder.call("db:routines.pauseHiddenAgents", { ...A, agentIds: ["a1", "ghost"], now }, () =>
      store.pauseForAgentsHiddenBeforeWork(["a1", "ghost"], new Date(now)),
    );
    recorder.call("db:routines.pauseHiddenAgents", { ...A, agentIds: ["a2"], now }, () =>
      store.pauseForAgentsHiddenBeforeWork(["a2"], new Date(now)),
    );
    dump();

    // Channel delete: the whole delete and the routine cleanup.
    now = tick("14:00:00");
    channelStore.delete("c1", "op-1");
    recorder.steps.push({
      kind: "call",
      method: "db:routines.deleteChannel",
      params: { channelId: "c1", operationId: "op-1", now },
      result: "<ignore>",
    });
    dump();
    recorder.call("db:routines.routeList", {}, () => routes.list());
    recorder.call("db:routines.routePendingRevocations", {}, () => routes.pendingRevocations());
    return { name: "routine-extras", steps: recorder.steps };
  } finally {
    vi.useRealTimers();
    close();
  }
}

async function mcpScenario(): Promise<Scenario> {
  const { database, close } = await open();
  let counter = 0;
  const ids = vi.spyOn(globalThis.crypto, "randomUUID").mockImplementation(() => {
    counter += 1;
    return `00000000-0000-4000-8000-${String(counter).padStart(12, "0")}`;
  });
  try {
    const recorder = new Recorder(database);
    const store = new McpServerStore(database, { warn: () => {} });
    const dump = () =>
      recorder.dump({
        projection_mcp_servers:
          "SELECT mcp_server_id, name, transport, enabled, command, args_json, env_json, env_passthrough_json, working_directory, url, headers_json, position, created_at, updated_at FROM projection_mcp_servers ORDER BY mcp_server_id",
      });
    const config = (name: string, extra: Record<string, unknown> = {}) => ({
      id: "",
      name,
      transport: "stdio" as const,
      enabled: true,
      command: "npx",
      args: ["-y", "pkg"],
      env: [{ key: "TOKEN", value: "sé€ret" }],
      envPassthrough: ["PATH"],
      workingDirectory: "/tmp",
      url: "",
      headers: [],
      ...extra,
    });
    let minute = 0;
    const nowText = () => `2026-10-01T08:${String(minute++).padStart(2, "0")}:00.000Z`;
    const rustSave = (saved: ReturnType<McpServerStore["save"]>, existing: boolean, now: string, status: string) =>
      recorder.steps.push({
        kind: "call",
        method: "db:mcp.save",
        params: {
          id: saved.id,
          existing,
          limit: 100,
          reserved: false,
          name: saved.name,
          transport: saved.transport,
          enabled: saved.enabled,
          command: saved.command,
          argsJson: JSON.stringify(saved.args),
          envJson: JSON.stringify(saved.env),
          envPassthroughJson: JSON.stringify(saved.envPassthrough),
          workingDirectory: saved.workingDirectory,
          url: saved.url,
          headersJson: JSON.stringify(saved.headers),
          now,
        },
        result: { status },
      });
    const save = (input: ReturnType<typeof config>, expected = "ok") => {
      const now = nowText();
      const known = input.id ? store.get(input.id) !== null : false;
      try {
        const saved = store.save(input as never, now);
        rustSave(saved, known, now, "ok");
        return saved;
      } catch (caught) {
        const message = (caught as Error).message;
        const status = /limit|at most|up to/i.test(message) ? "limit" : "nameTaken";
        if (expected === "ok" || message.length === 0) throw caught;
        if (expected === "gone") return null;
        rustSave({ ...input, id: input.id || "unused" } as never, known, now, status);
        return null;
      }
    };
    const a = save(config("alpha"));
    const b = save(
      config("bravo", {
        transport: "http",
        command: "",
        args: [],
        env: [],
        url: "https://mcp.example/b",
        headers: [{ key: "Authorization", value: "Bearer x" }],
      }),
    );
    save(config("charlie", { enabled: false }));
    dump();
    if (!a || !b) throw new Error("expected saves");
    save({ ...config("alpha-2"), id: a.id, args: ["-y", "pkg2"] });
    save({ ...config("bravo"), id: a.id }, "nameTaken");
    save({ ...config("alpha"), id: "unknown-id" }, "gone");
    dump();
    // Fill the table to its limit; a new server is refused, an existing one still saves.
    for (let index = 0; index < 97; index++) {
      const created = "2026-10-01T09:00:00.000Z";
      recorder.sql(
        "INSERT INTO projection_mcp_servers (mcp_server_id, name, transport, enabled, command, args_json, env_json, env_passthrough_json, working_directory, url, headers_json, position, created_at, updated_at) VALUES (?, ?, 'stdio', 1, 'x', '[]', '[]', '[]', '', '', '[]', ?, ?, ?)",
        `fill-${String(index).padStart(3, "0")}`,
        `fill-${index}`,
        100 + index,
        created,
        created,
      );
    }
    save(config("one-too-many"), "limit");
    save({ ...config("alpha-3"), id: a.id });
    dump();
    recorder.call("db:mcp.rows", {}, () =>
      database.connection.prepare("SELECT * FROM projection_mcp_servers ORDER BY position, mcp_server_id").all(),
    );
    recorder.call("db:mcp.row", { id: a.id }, () =>
      database.connection.prepare("SELECT * FROM projection_mcp_servers WHERE mcp_server_id = ?").get(a.id),
    );
    recorder.call("db:mcp.row", { id: "missing" }, () => null);
    // Enable, disable, remove.
    let now = nowText();
    store.setEnabled(b.id, false, now);
    recorder.steps.push({
      kind: "call",
      method: "db:mcp.setEnabled",
      params: { id: b.id, enabled: false, now },
      result: "<ignore>",
    });
    now = nowText();
    store.setEnabled(b.id, true, now);
    recorder.steps.push({
      kind: "call",
      method: "db:mcp.setEnabled",
      params: { id: b.id, enabled: true, now },
      result: "<ignore>",
    });
    store.remove("fill-001");
    recorder.steps.push({ kind: "call", method: "db:mcp.remove", params: { id: "fill-001" }, result: "<ignore>" });
    dump();
    // Catalog migration: a pinned npx row and a remote bridge row convert, others stay.
    const seed = (id: string, name: string, transport: string, command: string, args: string[]) =>
      recorder.sql(
        "INSERT INTO projection_mcp_servers (mcp_server_id, name, transport, enabled, command, args_json, env_json, env_passthrough_json, working_directory, url, headers_json, position, created_at, updated_at) VALUES (?, ?, ?, 1, ?, ?, '[]', '[]', '', '', '[]', ?, ?, ?)",
        id,
        name,
        transport,
        command,
        JSON.stringify(args),
        500 + recorder.steps.length,
        "2026-10-01T09:00:00.000Z",
        "2026-10-01T09:00:00.000Z",
      );
    seed("cat-1", "apple-apps", "stdio", "npx", ["-y", "mcp-icloud@2.1.3"]);
    seed("cat-2", "linear", "stdio", "npx", ["-y", "mcp-remote@latest", "https://mcp.linear.app/sse"]);
    seed("cat-3", "notion", "stdio", "npx", ["-y", "mcp-remote@latest", "https://elsewhere.example"]);
    seed("cat-4", "stripe", "http", "npx", ["-y", "mcp-remote@latest", "https://mcp.stripe.com"]);
    seed("cat-5", "figma", "stdio", "npx", ["-y", "mcp-remote@latest", "https://mcp.figma.com/mcp"]);
    now = nowText();
    const converted = store.migrateCatalogRows(now);
    recorder.steps.push({
      kind: "call",
      method: "db:mcp.migrateCatalog",
      params: {
        now,
        pins: CATALOG_PIN_MOVES.map((pin) => ({ name: pin.name, earlier: pin.earlier, current: pin.current })),
        bridges: [
          { name: "canva", remoteUrl: "https://mcp.canva.com/mcp", url: "https://mcp.canva.com/mcp" },
          { name: "linear", remoteUrl: "https://mcp.linear.app/sse", url: "https://mcp.linear.app/mcp" },
          { name: "notion", remoteUrl: "https://mcp.notion.com/mcp", url: "https://mcp.notion.com/mcp" },
          { name: "figma", remoteUrl: "https://mcp.figma.com/mcp", url: "https://mcp.figma.com/mcp" },
          { name: "sentry", remoteUrl: "https://mcp.sentry.dev/mcp", url: "https://mcp.sentry.dev/mcp" },
          { name: "stripe", remoteUrl: "https://mcp.stripe.com", url: "https://mcp.stripe.com" },
        ],
      },
      result: converted,
    });
    dump();
    return { name: "mcp", steps: recorder.steps };
  } finally {
    ids.mockRestore();
    close();
  }
}

async function workflowsScenario(): Promise<Scenario> {
  const { database, close } = await open();
  vi.useFakeTimers({ toFake: ["Date"] });
  try {
    const recorder = new Recorder(database);
    let counter = 0;
    const createId = () => `wf-id-${String(++counter).padStart(4, "0")}`;
    const peekId = () => `wf-id-${String(counter + 1).padStart(4, "0")}`;
    const nextDue = (_schedule: unknown, _tz: string | null, at: Date) =>
      new Date(at.getTime() + 3_600_000).toISOString();
    const store = new WorkflowStore({ database, createId, nextDueAt: nextDue as never });
    const at = (time: string, day = "01") => `2026-10-${day}T${time}.000Z`;
    const clock = (time: string, day = "01") => {
      vi.setSystemTime(new Date(at(time, day)));
      return new Date(at(time, day));
    };
    const dump = () =>
      recorder.dump({
        workflows:
          "SELECT workflow_id, title, paused, graph_revision, next_run_number, strokes_json, created_at, updated_at FROM workflows ORDER BY workflow_id",
        workflow_nodes:
          "SELECT workflow_id, node_id, position, kind, agent_id, x, y, width, height, font, locked, fields_json, schedule_json FROM workflow_nodes ORDER BY workflow_id, node_id",
        workflow_edges:
          "SELECT workflow_id, edge_id, position, from_node_id, to_node_id, port_type, branch FROM workflow_edges ORDER BY workflow_id, edge_id",
        workflow_triggers:
          "SELECT workflow_id, node_id, kind, timezone, schedule_json, next_due_at, updated_at FROM workflow_triggers ORDER BY workflow_id, node_id",
        workflow_trigger_webhooks:
          "SELECT workflow_id, node_id, route_id, secret_ciphertext, url FROM workflow_trigger_webhooks ORDER BY workflow_id, node_id",
        workflow_versions:
          "SELECT version_id, workflow_id, graph_revision, kind, graph_json, created_at FROM workflow_versions ORDER BY version_id",
        projection_webhook_route_revocations:
          "SELECT route_id, created_at FROM projection_webhook_route_revocations ORDER BY route_id",
      });
    // The rows TS would send to Rust for a graph write (the mirror of WorkflowStore.#plan; the routing test checks the real one).
    // biome-ignore-start lint/suspicious/noExplicitAny: scenario graph literals are not typed as WorkflowGraph
    type PlanGraph = { nodes: any[]; edges: any[]; strokes: unknown[] };
    // biome-ignore-end lint/suspicious/noExplicitAny: scenario graph literals are not typed as WorkflowGraph
    const plan = (graph: PlanGraph, now: Date) => ({
      nodes: graph.nodes.map((node) => ({
        id: node.id,
        kind: node.kind,
        agentId:
          node.kind === "agent" && typeof node.fields.agentId === "string" && node.fields.agentId
            ? node.fields.agentId
            : null,
        x: node.at.x,
        y: node.at.y,
        width: node.size?.width ?? null,
        height: node.size?.height ?? null,
        font: node.size?.font ?? null,
        locked: node.locked === true,
        fieldsJson: JSON.stringify(node.fields),
        scheduleJson: node.schedule ? JSON.stringify(node.schedule) : null,
      })),
      edges: graph.edges.map((edge) => ({
        id: edge.id,
        from: edge.from,
        to: edge.to,
        type: edge.type,
        branch: edge.branch ?? null,
      })),
      triggers: graph.nodes.flatMap((node) => {
        if (node.kind !== "trigger") return [];
        const kind = node.fields.trigger ?? "manual";
        if (!["manual", "schedule", "webhook"].includes(kind)) return [];
        const timezone = nodeTimezone(node as never);
        const scheduleJson = kind === "schedule" && node.schedule ? JSON.stringify(node.schedule) : null;
        const nextDueAt = kind === "schedule" && node.schedule ? nextDue(node.schedule, timezone, now) : null;
        return [{ nodeId: node.id, kind, timezone, scheduleJson, nextDueAt }];
      }),
      strokesJson: JSON.stringify(graph.strokes),
    });
    const node = (
      id: string,
      kind: string,
      x: number,
      fields: Record<string, unknown> = {},
      extra: Record<string, unknown> = {},
    ) => ({
      id,
      kind,
      at: { x, y: x / 2 },
      fields,
      ...extra,
    });
    const graphA = {
      nodes: [
        node("t1", "trigger", 0, { trigger: "manual" }),
        node("l1", "llm", 100, { prompt: "héllo ✓" }, { size: { width: 200, height: 80 }, locked: true }),
        node("a1", "agent", 200, { agentId: "agent-9" }),
      ],
      edges: [
        { id: "e1", from: "t1", to: "l1", type: "text" },
        { id: "e2", from: "l1", to: "a1", type: "text" },
      ],
      strokes: [{ id: "s1", brush: "pen", color: "red", width: 2, points: [{ x: 1, y: 2 }] }],
    };
    const graphB = {
      nodes: [
        node(
          "t1",
          "trigger",
          0,
          { trigger: "schedule", timezone: "UTC" },
          { schedule: { kind: "daily", time: "09:00" } },
        ),
        node("t2", "trigger", 50, { trigger: "webhook" }),
        node("p1", "llm", 100, { prompt: "x" }),
      ],
      edges: [{ id: "e1", from: "t1", to: "p1", type: "text" }],
      strokes: [],
    };
    let now = clock("08:00:00");
    const created: string[] = [];
    const create = (title: string, graph: typeof graphA, paused?: true) => {
      const workflowId = peekId();
      const detail = store.create({ title, graph: graph as never, ...(paused ? { paused } : {}) }, now);
      recorder.steps.push({
        kind: "call",
        method: "db:workflows.create",
        params: {
          workflowId,
          title: title.trim(),
          paused: paused === true,
          now: now.toISOString(),
          plan: plan(graph, now),
        },
        result: "<ignore>",
      });
      created.push(detail.summary.id);
      return detail;
    };
    const readAll = (workflowId: string) => {
      const q = (sql: string, ...args: string[]) => json(database.connection.prepare(sql).all(...args));
      recorder.steps.push({
        kind: "call",
        method: "db:workflows.summary",
        params: { workflowId },
        result: json(
          database.connection
            .prepare(
              "SELECT w.workflow_id, w.title, w.graph_revision, w.strokes_json, w.updated_at, w.paused, (SELECT COUNT(*) FROM workflow_nodes AS n WHERE n.workflow_id = w.workflow_id AND n.kind NOT IN ('text', 'note', 'shape')) AS steps, (SELECT r.status FROM workflow_runs AS r WHERE r.workflow_id = w.workflow_id ORDER BY r.started_at DESC, r.run_id DESC LIMIT 1) AS last_run_status, (SELECT COALESCE(r.ended_at, r.started_at) FROM workflow_runs AS r WHERE r.workflow_id = w.workflow_id ORDER BY r.started_at DESC, r.run_id DESC LIMIT 1) AS last_run_at FROM workflows AS w WHERE w.workflow_id = ?",
            )
            .get(workflowId),
        ),
      });
      recorder.steps.push({
        kind: "call",
        method: "db:workflows.nodes",
        params: { workflowId },
        result: q("SELECT * FROM workflow_nodes WHERE workflow_id = ? ORDER BY position, node_id", workflowId),
      });
      recorder.steps.push({
        kind: "call",
        method: "db:workflows.edges",
        params: { workflowId },
        result: q("SELECT * FROM workflow_edges WHERE workflow_id = ? ORDER BY position, edge_id", workflowId),
      });
      recorder.steps.push({
        kind: "call",
        method: "db:workflows.triggers",
        params: { workflowId },
        result: q(
          "SELECT t.node_id, t.kind, t.next_due_at, h.url FROM workflow_triggers AS t LEFT JOIN workflow_trigger_webhooks AS h ON h.workflow_id = t.workflow_id AND h.node_id = t.node_id WHERE t.workflow_id = ? ORDER BY t.node_id",
          workflowId,
        ),
      });
      recorder.steps.push({
        kind: "call",
        method: "db:workflows.versions",
        params: { workflowId },
        result: q(
          "SELECT version_id, graph_revision, kind, created_at FROM workflow_versions WHERE workflow_id = ? ORDER BY created_at DESC, version_id DESC",
          workflowId,
        ),
      });
      recorder.steps.push({
        kind: "call",
        method: "db:workflows.revision",
        params: { workflowId },
        result: json(
          (
            database.connection.prepare("SELECT graph_revision FROM workflows WHERE workflow_id = ?").get(workflowId) as
              | { graph_revision: number }
              | undefined
          )?.graph_revision ?? null,
        ),
      });
    };
    const a = create("  First  ", graphA);
    const b = create("Second", graphB, true);
    dump();
    for (const workflow of [a, b]) readAll(workflow.summary.id);
    recorder.call("db:workflows.summaries", {}, () =>
      database.connection
        .prepare(
          "SELECT w.workflow_id, w.title, w.graph_revision, w.strokes_json, w.updated_at, w.paused, (SELECT COUNT(*) FROM workflow_nodes AS n WHERE n.workflow_id = w.workflow_id AND n.kind NOT IN ('text', 'note', 'shape')) AS steps, (SELECT r.status FROM workflow_runs AS r WHERE r.workflow_id = w.workflow_id ORDER BY r.started_at DESC, r.run_id DESC LIMIT 1) AS last_run_status, (SELECT COALESCE(r.ended_at, r.started_at) FROM workflow_runs AS r WHERE r.workflow_id = w.workflow_id ORDER BY r.started_at DESC, r.run_id DESC LIMIT 1) AS last_run_at FROM workflows AS w ORDER BY w.updated_at DESC, w.workflow_id",
        )
        .all(),
    );
    recorder.call("db:workflows.allNodes", {}, () =>
      database.connection.prepare("SELECT * FROM workflow_nodes ORDER BY workflow_id, position, node_id").all(),
    );
    recorder.call("db:workflows.allEdges", {}, () =>
      database.connection.prepare("SELECT * FROM workflow_edges ORDER BY workflow_id, position, edge_id").all(),
    );
    recorder.call("db:workflows.workflowsOfAgent", { agentId: "agent-9" }, () =>
      store.workflowsOfAgent("agent-9").map((workflow_id) => ({ workflow_id })),
    );
    recorder.call("db:workflows.savedNodes", { ids: ["t1", "l1", "zz"] }, () =>
      database.connection.prepare("SELECT * FROM workflow_nodes WHERE node_id IN (?, ?, ?)").all("t1", "l1", "zz"),
    );
    recorder.call("db:workflows.nodeKinds", { workflowId: a.summary.id }, () =>
      database.connection.prepare("SELECT node_id, kind FROM workflow_nodes WHERE workflow_id = ?").all(a.summary.id),
    );
    // A webhook route on the trigger of the second workflow, then rename, pause, save.
    recorder.sql(
      "INSERT INTO workflow_trigger_webhooks (workflow_id, node_id, route_id, secret_ciphertext, url, created_at, updated_at) VALUES (?, 't2', 'wf-route-1', 'sealed', NULL, ?, ?)",
      b.summary.id,
      at("08:00:00"),
      at("08:00:00"),
    );
    // The workflow's webhook route through the route store (real `workflow_trigger_webhooks` rows).
    const routes = new WebhookRouteStore(database);
    const wfB = b.summary.id;
    recorder.call("db:routines.routeFind", { routeId: "wf-route-1" }, () => routes.find("wf-route-1"));
    recorder.call("db:routines.routeList", {}, () => routes.list());
    recorder.call("db:routines.routeHasWorkflow", { workflowId: wfB, nodeId: "t2" }, () =>
      routes.hasWorkflowRoute(wfB, "t2"),
    );
    recorder.call("db:routines.routeHasWorkflow", { workflowId: wfB, nodeId: "t1" }, () =>
      routes.hasWorkflowRoute(wfB, "t1"),
    );
    recorder.steps.push({
      kind: "call",
      method: "db:routines.routeRotateWorkflowSecret",
      params: { workflowId: wfB, nodeId: "t2", routeId: "unused", secretCiphertext: "sealed-2", now: at("08:05:00") },
      result: json(routes.rotateWorkflowSecret(wfB, "t2", "sealed-2", new Date(at("08:05:00")))),
    });
    recorder.steps.push({
      kind: "call",
      method: "db:routines.routeRotateWorkflowSecret",
      params: {
        workflowId: wfB,
        nodeId: "t1",
        routeId: "wf-route-new",
        secretCiphertext: "sealed-3",
        now: at("08:05:00"),
      },
      result: json(routes.rotateWorkflowSecret(wfB, "t1", "sealed-3", new Date(at("08:05:00")))),
    });
    recorder.callEffect("db:routines.routeSetUrl", { routeId: "wf-route-1", url: "https://relay.example/wf" }, () =>
      routes.setUrl("wf-route-1", "https://relay.example/wf"),
    );
    recorder.call("db:routines.routeFind", { routeId: "wf-route-1" }, () => routes.find("wf-route-1"));
    const replaced = routes.replaceRouteId("wf-route-1", new Date(at("08:06:00")));
    recorder.steps.push({
      kind: "call",
      method: "db:routines.routeReplaceId",
      params: { routeId: "wf-route-1", replacement: replaced, now: at("08:06:00") },
      result: json(replaced),
    });
    recorder.call("db:routines.routeList", {}, () => routes.list());
    now = clock("08:10:00");
    store.rename(a.summary.id, "  Renamed ", now);
    recorder.steps.push({
      kind: "call",
      method: "db:workflows.rename",
      params: { workflowId: a.summary.id, title: "Renamed", now: now.toISOString() },
      result: 1,
    });
    recorder.steps.push({
      kind: "call",
      method: "db:workflows.rename",
      params: { workflowId: "nope", title: "x", now: now.toISOString() },
      result: 0,
    });
    now = clock("08:11:00");
    store.setPaused(a.summary.id, true, now);
    recorder.steps.push({
      kind: "call",
      method: "db:workflows.setPaused",
      params: { workflowId: a.summary.id, paused: true, now: now.toISOString() },
      result: 1,
    });
    // Save: stale base revision is a TS-side conflict; a good save bumps the revision and adds an auto version.
    const next = {
      ...graphA,
      nodes: [
        graphA.nodes[0],
        { ...graphA.nodes[1], at: { x: 150, y: 10 } },
        node(
          "t3",
          "trigger",
          300,
          { trigger: "schedule", timezone: "Europe/Berlin" },
          { schedule: { kind: "hourly", minute: 5 } },
        ),
      ],
      edges: [graphA.edges[0]],
      strokes: [],
    };
    now = clock("08:20:00");
    const saveId = peekId();
    const r0 = store.detail(a.summary.id)?.revision ?? -1;
    const saved = store.saveGraph(a.summary.id, r0, next as never, now);
    if (!(saved as { ok: boolean }).ok) throw new Error("save failed");
    recorder.steps.push({
      kind: "call",
      method: "db:workflows.saveGraph",
      params: {
        workflowId: a.summary.id,
        baseRevision: r0,
        plan: plan(next, now),
        now: now.toISOString(),
        versionId: saveId,
        intervalMs: 300000,
        maxVersions: 50,
        graphJson: JSON.stringify(next),
      },
      result: { status: "ok", revision: r0 + 1 },
    });
    recorder.steps.push({
      kind: "call",
      method: "db:workflows.saveGraph",
      params: {
        workflowId: a.summary.id,
        baseRevision: r0,
        plan: plan(next, now),
        now: now.toISOString(),
        versionId: "unused",
        intervalMs: 300000,
        maxVersions: 50,
        graphJson: JSON.stringify(next),
      },
      result: { status: "conflict" },
    });
    recorder.steps.push({
      kind: "call",
      method: "db:workflows.saveGraph",
      params: {
        workflowId: "nope",
        baseRevision: r0,
        plan: plan(next, now),
        now: now.toISOString(),
        versionId: "unused",
        intervalMs: 300000,
        maxVersions: 50,
        graphJson: "{}",
      },
      result: { status: "missing" },
    });
    // A second save within five minutes adds no version; the webhook trigger becomes a manual one: route revoked.
    now = clock("08:22:00");
    const graphB2 = {
      ...graphB,
      nodes: [graphB.nodes[0], node("t2", "trigger", 50, { trigger: "manual" }), graphB.nodes[2]],
    };
    const rb = store.detail(b.summary.id)?.revision ?? -1;
    const idB = peekId();
    const saved2 = store.saveGraph(b.summary.id, rb, graphB2 as never, now);
    if (!(saved2 as { ok: boolean }).ok) throw new Error("save 2 failed");
    recorder.steps.push({
      kind: "call",
      method: "db:workflows.saveGraph",
      params: {
        workflowId: b.summary.id,
        baseRevision: rb,
        plan: plan(graphB2, now),
        now: now.toISOString(),
        versionId: idB,
        intervalMs: 300000,
        maxVersions: 50,
        graphJson: JSON.stringify(graphB2),
      },
      result: { status: "ok", revision: rb + 1 },
    });
    // A save after six minutes adds another version.
    now = clock("08:30:00");
    const idBeforeThird = peekId();
    store.saveGraph(a.summary.id, r0 + 1, next as never, now);
    recorder.steps.push({
      kind: "call",
      method: "db:workflows.saveGraph",
      params: {
        workflowId: a.summary.id,
        baseRevision: r0 + 1,
        plan: plan(next, now),
        now: now.toISOString(),
        versionId: idBeforeThird,
        intervalMs: 300000,
        maxVersions: 50,
        graphJson: JSON.stringify(next),
      },
      result: { status: "ok", revision: r0 + 2 },
    });
    dump();
    for (const workflow of [a, b]) readAll(workflow.summary.id);
    // Triggers: next due, due list, advance (once; the second time the due time no longer matches).
    recorder.call("db:workflows.nextTriggerDueAt", {}, () =>
      store.nextTriggerDueAt() === null
        ? null
        : database.connection
            .prepare(
              "SELECT MIN(t.next_due_at) AS due FROM workflow_triggers AS t WHERE t.kind = 'schedule' AND t.next_due_at IS NOT NULL AND NOT EXISTS (SELECT 1 FROM workflow_runs AS r WHERE r.workflow_id = t.workflow_id AND r.status IN ('running', 'approval', 'stopping'))",
            )
            .get(),
    );
    now = clock("12:00:00");
    const dueRows = database.connection
      .prepare(
        "SELECT t.workflow_id, t.node_id, t.schedule_json, t.timezone, t.next_due_at FROM workflow_triggers AS t WHERE t.kind = 'schedule' AND t.next_due_at IS NOT NULL AND t.next_due_at <= ? AND NOT EXISTS (SELECT 1 FROM workflow_runs AS r WHERE r.workflow_id = t.workflow_id AND r.status IN ('running', 'approval', 'stopping')) ORDER BY t.next_due_at, t.workflow_id, t.node_id",
      )
      .all(now.toISOString());
    recorder.steps.push({
      kind: "call",
      method: "db:workflows.dueTriggers",
      params: { now: now.toISOString() },
      result: json(dueRows),
    });
    const due = store.dueTriggers(now);
    if (due.length === 0) throw new Error("expected due triggers");
    const first = due[0] as (typeof due)[number];
    const advanced = store.advanceTrigger(first, "2026-10-02T09:00:00.000Z", now);
    const advanceParams = {
      workflowId: first.workflowId,
      nodeId: first.nodeId,
      dueAt: first.dueAt,
      nextDueAt: "2026-10-02T09:00:00.000Z",
      now: now.toISOString(),
    };
    recorder.steps.push({
      kind: "call",
      method: "db:workflows.advanceTrigger",
      params: advanceParams,
      result: advanced,
    });
    recorder.steps.push({
      kind: "call",
      method: "db:workflows.advanceTrigger",
      params: advanceParams,
      result: store.advanceTrigger(first, "2026-10-02T09:00:00.000Z", now),
    });
    // Versions: restore the oldest, then a run version (skipped when the newest has the same revision).
    const versions = store.versions(a.summary.id);
    const oldest = versions[versions.length - 1] as (typeof versions)[number];
    recorder.call("db:workflows.versionGraph", { workflowId: a.summary.id, versionId: oldest.id }, () =>
      database.connection
        .prepare("SELECT graph_json FROM workflow_versions WHERE workflow_id = ? AND version_id = ?")
        .get(a.summary.id, oldest.id),
    );
    recorder.call("db:workflows.versionGraph", { workflowId: a.summary.id, versionId: "missing" }, () => null);
    now = clock("13:00:00");
    const before = store.detail(a.summary.id);
    const restoreId = peekId();
    const restoredGraph = store.versionGraph(a.summary.id, oldest.id);
    store.restoreVersion(a.summary.id, oldest.id, now);
    recorder.steps.push({
      kind: "call",
      method: "db:workflows.restore",
      params: {
        workflowId: a.summary.id,
        expectedRevision: before?.revision,
        plan: plan(restoredGraph as never, now),
        now: now.toISOString(),
        versionId: restoreId,
        currentGraphJson: JSON.stringify(before?.graph),
        maxVersions: 50,
      },
      result: { status: "ok" },
    });
    recorder.steps.push({
      kind: "call",
      method: "db:workflows.restore",
      params: {
        workflowId: a.summary.id,
        expectedRevision: -5,
        plan: plan(restoredGraph as never, now),
        now: now.toISOString(),
        versionId: "unused",
        currentGraphJson: "{}",
        maxVersions: 50,
      },
      result: { status: "conflict" },
    });
    now = clock("13:10:00");
    const runGraph = { nodes: [graphA.nodes[0]], edges: [], strokes: [] };
    for (const revision of [store.detail(a.summary.id)?.revision ?? 0, 99]) {
      const versionId = peekId();
      store.addRunVersion(a.summary.id, revision, runGraph as never, now);
      recorder.steps.push({
        kind: "call",
        method: "db:workflows.addRunVersion",
        params: {
          workflowId: a.summary.id,
          revision,
          graphJson: JSON.stringify(runGraph),
          versionId,
          now: now.toISOString(),
          maxVersions: 50,
        },
        result: "<ignore>",
      });
    }
    dump();
    // Remove: routes revoked and rows cascade away; removing again is false.
    now = clock("14:00:00");
    recorder.steps.push({
      kind: "call",
      method: "db:workflows.remove",
      params: { workflowId: b.summary.id, now: now.toISOString() },
      result: store.remove(b.summary.id, now),
    });
    recorder.steps.push({
      kind: "call",
      method: "db:workflows.remove",
      params: { workflowId: b.summary.id, now: now.toISOString() },
      result: store.remove(b.summary.id, now),
    });
    dump();
    return { name: "workflows", steps: recorder.steps };
  } finally {
    vi.useRealTimers();
    close();
  }
}

async function workflowRunsScenario(): Promise<Scenario> {
  const { database, close } = await open();
  vi.useFakeTimers({ toFake: ["Date"] });
  try {
    const recorder = new Recorder(database);
    let counter = 0;
    const createId = () => `run-id-${String(++counter).padStart(4, "0")}`;
    const peekId = () => `run-id-${String(counter + 1).padStart(4, "0")}`;
    const store = new WorkflowRunStore({ database, createId });
    const at = (time: string, day = "01") => `2026-10-${day}T${time}.000Z`;
    const clock = (time: string, day = "01") => {
      vi.setSystemTime(new Date(at(time, day)));
      return new Date(at(time, day));
    };
    const dump = () =>
      recorder.dump({
        workflows: "SELECT workflow_id, title, next_run_number FROM workflows ORDER BY workflow_id",
        workflow_runs:
          "SELECT run_id, workflow_id, number, trigger_node_id, from_node_id, source, scheduled_for, idempotency_key, graph_revision, graph_json, payload, status, error, started_at, ended_at, updated_at FROM workflow_runs ORDER BY run_id",
        workflow_steps:
          "SELECT step_id, workflow_id, run_id, node_id, attempt, request_id, kind, agent_id, status, input, settings_json, sources_json, output, branch, error, started_at, ended_at, created_at, updated_at FROM workflow_steps ORDER BY step_id",
        workflow_webhook_receipts:
          "SELECT receipt_id, workflow_id, node_id, delivery_id, status, reason, run_id, received_at FROM workflow_webhook_receipts ORDER BY receipt_id",
      });
    recorder.sql(
      "INSERT INTO workflows (workflow_id, title, paused, created_at, updated_at) VALUES ('w1', 'One', 0, ?, ?)",
      at("08:00:00"),
      at("08:00:00"),
    );
    const graph = {
      nodes: [{ id: "t1", kind: "trigger", at: { x: 0, y: 0 }, fields: { trigger: "manual" } }],
      edges: [],
      strokes: [],
    };
    let now = clock("09:00:00");
    const start = (key: string, workflowId = "w1", extra: Record<string, unknown> = {}) => {
      const runId = peekId();
      const input = {
        workflowId,
        triggerNodeId: "t1",
        fromNodeId: null,
        source: "manual",
        scheduledFor: null,
        idempotencyKey: key,
        revision: 3,
        graph,
        payload: "héllo ✓",
        ...extra,
      };
      const params = {
        workflowId,
        idempotencyKey: key,
        runId,
        triggerNodeId: input.triggerNodeId,
        fromNodeId: input.fromNodeId,
        source: input.source,
        scheduledFor: input.scheduledFor,
        revision: 3,
        graphJson: JSON.stringify(graph),
        payload: input.payload,
        now: now.toISOString(),
      };
      recorder.call("db:workflows.startRun", params, () => {
        const result = store.startRun(input as never, now);
        return { created: result.created, runId: result.run.id };
      });
    };
    start("k1");
    start("k1");
    now = clock("09:05:00");
    start("k2", "w1", { source: "schedule", scheduledFor: at("09:00:00"), payload: null, fromNodeId: "t1" });
    start("k3", "nope");
    dump();
    const run1 = database.connection.prepare("SELECT run_id FROM workflow_runs ORDER BY number LIMIT 1").get() as {
      run_id: string;
    };
    const step = (extra: Record<string, unknown>) => {
      const stepId = peekId();
      const input = {
        workflowId: "w1",
        runId: run1.run_id,
        nodeId: "n1",
        kind: "llm",
        requestId: "req-1",
        agentId: null,
        status: "running",
        input: "in",
        ...extra,
      };
      const row = recorder.call(
        "db:workflows.addStep",
        {
          stepId,
          workflowId: input.workflowId,
          runId: input.runId,
          nodeId: input.nodeId,
          requestId: input.requestId,
          kind: input.kind,
          agentId: input.agentId,
          status: input.status,
          input: input.input,
          settingsJson: (extra.settings ? JSON.stringify(extra.settings) : null) as string | null,
          sourcesJson: null,
          output: (extra.output as string | undefined) ?? null,
          branch: (extra.branch as string | undefined) ?? null,
          error: (extra.error as string | undefined) ?? null,
          now: now.toISOString(),
        },
        () => {
          const stored = store.addStep(input as never, now);
          const raw = database.connection
            .prepare(
              "SELECT step_id, workflow_id, run_id, node_id, attempt, kind, agent_id, status, delivery_id, turn_id, input, settings_json, sources_json, output, branch, error, started_at, ended_at, created_at, rowid AS sequence FROM workflow_steps WHERE step_id = ?",
            )
            .get(stored.id);
          return raw;
        },
      );
      return row;
    };
    now = clock("09:10:00");
    step({});
    step({});
    step({ requestId: "req-2", status: "done", output: "answer", branch: null, settings: { a: 1 } });
    step({ requestId: "req-3", nodeId: "n2", agentId: "agent-1", kind: "agent" });
    step({ requestId: "req-4", runId: null, nodeId: "solo", status: "failed", error: "boom" });
    step({ requestId: "req-5", status: "approval" });
    dump();
    const receipt = (
      delivery: string,
      day: string,
      status: "started" | "ignored",
      reason: "busy" | "refused" | null,
      runId: string | null,
    ) => {
      const receivedAt = at("10:00:00", day);
      const receiptId = peekId();
      const cutoff = new Date(Date.parse(receivedAt) - 7 * 24 * 60 * 60 * 1000).toISOString();
      recorder.call(
        "db:workflows.addReceipt",
        { workflowId: "w1", nodeId: "t1", deliveryId: delivery, status, reason, runId, receivedAt, receiptId, cutoff },
        () => {
          store.addWebhookReceipt({
            workflowId: "w1",
            nodeId: "t1",
            deliveryId: delivery,
            status,
            reason,
            runId,
            receivedAt,
          });
          return null;
        },
      );
    };
    receipt("d1", "01", "started", null, run1.run_id);
    receipt("d2", "02", "ignored", "busy", null);
    receipt("d1", "03", "ignored", "refused", null);
    receipt("d3", "20", "started", null, run1.run_id);
    dump();
    return { name: "workflow-runs", steps: recorder.steps };
  } finally {
    vi.useRealTimers();
    close();
  }
}

async function workflowGithubScenario(): Promise<Scenario> {
  const { database, close } = await open();
  vi.useFakeTimers({ toFake: ["Date"] });
  try {
    const recorder = new Recorder(database);
    let counter = 0;
    const createId = () => `gh-id-${String(++counter).padStart(4, "0")}`;
    const nextDue = () => null;
    const runs = new WorkflowRunStore({ database, createId });
    const versions = new WorkflowStore({ database, createId, nextDueAt: nextDue as never });
    const github = new WorkflowGitHubStore({ database });
    const at = (time: string, day = "01") => `2026-11-${day}T${time}.000Z`;
    const clock = (time: string, day = "01") => {
      vi.setSystemTime(new Date(at(time, day)));
      return new Date(at(time, day));
    };
    const dump = () =>
      recorder.dump({
        workflow_runs:
          "SELECT run_id, workflow_id, number, trigger_node_id, source, idempotency_key, graph_revision, payload, status, started_at FROM workflow_runs ORDER BY run_id",
        workflow_steps:
          "SELECT step_id, run_id, node_id, attempt, request_id, kind, status, output, started_at, ended_at FROM workflow_steps ORDER BY step_id",
        workflow_versions:
          "SELECT version_id, workflow_id, graph_revision, kind, created_at FROM workflow_versions ORDER BY version_id",
        workflow_webhook_receipts:
          "SELECT receipt_id, workflow_id, node_id, delivery_id, status, reason, run_id, received_at FROM workflow_webhook_receipts ORDER BY receipt_id",
        workflow_github_deliveries:
          "SELECT workflow_id, node_id, delivery_id, event, repository, number, pull_request, title, received_at, outcome, reason, run_id, payload, caused_by_bot FROM workflow_github_deliveries ORDER BY workflow_id, node_id, delivery_id",
        workflow_github_runs:
          "SELECT run_id, workflow_id, node_id, delivery_id, repository, number, pull_request, title, caused_by_bot, started_at FROM workflow_github_runs ORDER BY run_id",
        workflow_github_actions:
          "SELECT action_key, workflow_id, run_id, step_id, repository, number, action, status, object_id, created_at, updated_at FROM workflow_github_actions ORDER BY action_key",
      });
    recorder.sql(
      "INSERT INTO workflows (workflow_id, title, paused, created_at, updated_at) VALUES ('w1', 'One', 0, ?, ?)",
      at("08:00:00"),
      at("08:00:00"),
    );
    for (const [position, nodeId] of ["t1", "t2"].entries())
      recorder.sql(
        "INSERT INTO workflow_nodes (workflow_id, node_id, position, kind, x, y, fields_json) VALUES ('w1', ?, ?, 'trigger', 0, 0, '{}')",
        nodeId,
        position,
      );
    const graph = {
      nodes: [{ id: "t1", kind: "trigger", at: { x: 0, y: 0 }, fields: { trigger: "manual" } }],
      edges: [],
      strokes: [],
    };
    const item = { repository: "o/r", number: 7, pullRequest: true, title: "Fix ✓" };
    let now = clock("09:00:00");
    // One composite start: the TS path runs the `created` callback in its transaction; the Rust call carries the same
    // writes as `after`. Ids: the run id first, then the version, the reused step, the receipt.
    const composite = (key: string, withGithub: boolean, revision = 2) => {
      const input = {
        workflowId: "w1",
        triggerNodeId: "t1",
        fromNodeId: null,
        source: withGithub ? "github" : "webhook",
        scheduledFor: null,
        idempotencyKey: key,
        revision,
        graph,
        payload: "p",
      };
      const before = counter;
      const runId = `gh-id-${String(before + 1).padStart(4, "0")}`;
      const started = now.toISOString();
      const delivery = {
        workflowId: "w1",
        nodeId: "t1",
        deliveryId: key,
        event: "pr.opened" as const,
        item,
        receivedAt: started,
        outcome: "started" as const,
        reason: null,
        runId,
        payload: null,
        causedByBot: true,
      };
      const receipt = {
        workflowId: "w1",
        nodeId: "t1",
        deliveryId: key,
        status: "started" as const,
        reason: null,
        runId,
        receivedAt: started,
      };
      const reused = {
        workflowId: "w1",
        runId,
        nodeId: "n1",
        kind: "llm" as const,
        requestId: `${runId}:n1:reused`,
        agentId: null,
        status: "done" as const,
        input: "in",
        settings: null,
        sources: null,
        output: "old",
        branch: null,
      };
      // Build the Rust writes with the ids the TS path will take (run id is taken first).
      counter = before + 1;
      const after = [
        versions.runVersionWrite("w1", revision, graph as never, now),
        runs.stepWrite(reused as never, now),
        ...(withGithub
          ? [
              github.runWrite({
                runId,
                workflowId: "w1",
                nodeId: "t1",
                deliveryId: key,
                item,
                causedByBot: true,
                startedAt: started,
              }),
              github.deliveryWrite(delivery),
            ]
          : [runs.receiptWrite(receipt)]),
      ];
      counter = before;
      recorder.call(
        "db:workflows.startRunWith",
        {
          workflowId: "w1",
          idempotencyKey: key,
          runId,
          triggerNodeId: "t1",
          fromNodeId: null,
          source: input.source,
          scheduledFor: null,
          revision,
          graphJson: JSON.stringify(graph),
          payload: "p",
          now: started,
          after,
        },
        () => {
          const result = runs.startRun(input as never, now, (run) => {
            versions.addRunVersion("w1", revision, graph as never, now);
            runs.addStep(reused as never, now);
            if (withGithub) {
              github.addRun({
                runId: run.id,
                workflowId: "w1",
                nodeId: "t1",
                deliveryId: key,
                item,
                causedByBot: true,
                startedAt: run.startedAt,
              });
              github.addDelivery(delivery);
            } else runs.addWebhookReceipt(receipt);
          });
          return { created: result.created, runId: result.run.id };
        },
      );
    };
    composite("g1", true);
    composite("g1", true);
    now = clock("09:05:00");
    composite("h1", false, 3);
    dump();
    const effect = (write: { op: string; input: object }, run: () => void) =>
      recorder.callEffect(`db:workflows.${write.op}`, write.input as Record<string, unknown>, run);
    const waiting = {
      workflowId: "w1",
      nodeId: "t1",
      deliveryId: "d-wait",
      event: "pr.opened" as const,
      item,
      receivedAt: at("10:00:00"),
      outcome: "waiting" as const,
      reason: null,
      runId: null,
      payload: '{"a":1}',
      causedByBot: false,
    };
    effect(github.deliveryWrite(waiting), () => github.addDelivery(waiting));
    effect(github.deliveryWrite(waiting), () => github.addDelivery(waiting));
    effect(github.deliveryWrite({ ...waiting, deliveryId: "d-two", receivedAt: at("10:01:00") }), () =>
      github.addDelivery({ ...waiting, deliveryId: "d-two", receivedAt: at("10:01:00") }),
    );
    effect(github.endWaitingWrite(waiting, { reason: "filter" }), () =>
      github.endWaiting(waiting, { reason: "filter" }),
    );
    effect(github.endWaitingWrite(waiting, { reason: "self" }), () => github.endWaiting(waiting, { reason: "self" }));
    dump();
    // Offline rows: a new one, a merge within two minutes, a new one after a gap, then for another trigger.
    const offline = (from: string, to: string) => {
      const triggers = [
        { workflowId: "w1", nodeId: "t1", event: "pr.opened" as const },
        { workflowId: "w1", nodeId: "t2", event: "issue.opened" as const },
      ];
      recorder.callEffect("db:workflows.ghAddOffline", { triggers, from: from, to, mergeMs: 120000, limit: 50 }, () =>
        github.addOffline(triggers as never, new Date(from), new Date(to)),
      );
    };
    offline(at("11:00:00"), at("11:00:30"));
    offline(at("11:01:00"), at("11:01:30"));
    offline(at("11:10:00"), at("11:10:30"));
    dump();
    // Actions.
    const actionArgs = (key: string, step: string) => ({
      actionKey: key,
      workflowId: "w1",
      runId: null as never,
      stepId: step,
      repository: "o/r",
      number: 7,
      action: "comment" as const,
      objectKeys: ["a", "b"],
    });
    const when = clock("12:00:00");
    const start = actionArgs("k1", "s1");
    recorder.callEffect(
      "db:workflows.q",
      {
        op: "ghStartAction",
        args: ["k1", "w1", null, "s1", "o/r", 7, "comment", "a\nb", when.toISOString(), when.toISOString()],
      },
      () => github.startAction(start, when),
    );
    const later = clock("12:05:00");
    recorder.callEffect(
      "db:workflows.q",
      { op: "ghFinishAction", args: [null, "a\nb\nc", later.toISOString(), "k1"] },
      () => github.finishAction("k1", null, ["a", "b", "c"], later),
    );
    recorder.callEffect(
      "db:workflows.q",
      {
        op: "ghStartAction",
        args: ["k2", "w1", null, "s2", "o/r", null, "reopen", null, later.toISOString(), later.toISOString()],
      },
      () => github.startAction({ ...actionArgs("k2", "s2"), number: null, action: "reopen", objectKeys: [] }, later),
    );
    recorder.callEffect("db:workflows.q", { op: "ghDropAction", args: ["k2"] }, () => github.dropAction("k2"));
    dump();
    return { name: "workflow-github", steps: recorder.steps };
  } finally {
    vi.useRealTimers();
    close();
  }
}

async function channelReadsScenario(): Promise<Scenario> {
  const { database, close } = await open();
  vi.useFakeTimers({ toFake: ["Date"] });
  try {
    const recorder = new Recorder(database);
    const store = new ConversationReadStore(database);
    const dump = () =>
      recorder.dump({
        projection_thread_reads:
          "SELECT thread_id, member_id, through_message_id, updated_at FROM projection_thread_reads ORDER BY thread_id, member_id",
        orchestration_events:
          "SELECT aggregate_type, aggregate_id, event_type, CASE WHEN aggregate_type = 'thread' THEN occurred_at END AS occurred_at, payload_json FROM orchestration_events WHERE aggregate_type = 'thread-read' ORDER BY sequence",
      });
    recorder.sql(
      "INSERT INTO projection_threads (thread_id, agent_id, title, created_at, updated_at, last_event_sequence) VALUES ('t1', 'a1', 'T', '2026-12-01T08:00:00.000Z', '2026-12-01T08:00:00.000Z', 0)",
    );
    const message = (id: string) => ({ id, author: "agent", itemType: "message" });
    const save = (
      at: string,
      member: string,
      event: "initialized" | "marked",
      through: string | null,
      run: () => void,
    ) => {
      vi.setSystemTime(new Date(at));
      recorder.callEffect(
        "db:channels.saveThreadRead",
        {
          commandId: `thread-read:${event}:t1:${member}:${at}`,
          event,
          threadId: "t1",
          memberId: member,
          throughMessageId: through,
          updatedAt: at,
          payloadJson: JSON.stringify({ threadId: "t1", memberId: member, throughMessageId: through }),
        },
        run,
      );
    };
    const snapshot = { threadId: "t1", messages: [message("m1"), message("m2"), message("m3")] } as never;
    save("2026-12-01T09:00:00.000Z", "u1", "initialized", null, () => store.readState("u1", snapshot));
    save("2026-12-01T09:00:30.000Z", "u1", "marked", "m3", () => store.markRead("u1", snapshot, "m3"));
    save("2026-12-01T09:01:00.000Z", "u1", "marked", null, () => store.markUnread("u1", snapshot));
    save("2026-12-01T09:02:00.000Z", "u1", "marked", "m2", () => store.markRead("u1", snapshot, "m2"));
    save("2026-12-01T09:03:00.000Z", "u2", "marked", "m1", () => store.markRead("u2", snapshot, "m1"));
    dump();
    return { name: "channel-reads", steps: recorder.steps };
  } finally {
    vi.useRealTimers();
    close();
  }
}

async function teamChatScenario(): Promise<Scenario> {
  const { database, close } = await open();
  vi.useFakeTimers({ toFake: ["Date"] });
  try {
    const recorder = new Recorder(database);
    const store = new TeamChatStore(database);
    const dump = () =>
      recorder.dump({
        projection_direct_threads:
          "SELECT thread_id, member_a_id, member_b_id, created_at, updated_at, last_message_id, last_event_sequence FROM projection_direct_threads ORDER BY thread_id",
        projection_direct_messages:
          "SELECT message_id, thread_id, sender_member_id, recipient_member_id, text, created_at, message_json, last_event_sequence FROM projection_direct_messages ORDER BY message_id",
        projection_direct_reads:
          "SELECT thread_id, member_id, last_read_sequence, updated_at FROM projection_direct_reads ORDER BY thread_id, member_id",
        orchestration_events:
          "SELECT aggregate_type, aggregate_id, event_type, CASE WHEN aggregate_type = 'thread' THEN occurred_at END AS occurred_at, payload_json FROM orchestration_events WHERE aggregate_type = 'direct-thread' ORDER BY sequence",
      });
    const send = (id: string, from: string, to: string, text: string, at: string) => {
      const threadId = directThreadId(from, to);
      const members = [from, to].sort((a, b) => a.localeCompare(b));
      recorder.call(
        "db:channels.sendDirectMessage",
        {
          commandId: `direct-message:${from}:${id}`,
          message: {
            id,
            threadId,
            senderMemberId: from,
            recipientMemberId: to,
            text,
            createdAt: at,
            sequence: 0,
          },
          memberA: members[0],
          memberB: members[1],
        },
        () =>
          store.sendMessage({ clientMessageId: id, senderMemberId: from, recipientMemberId: to, text, createdAt: at }),
      );
    };
    send("m1", "alice", "bob", "héllo ✓", "2026-12-02T09:00:00.000Z");
    send("m2", "bob", "alice", "hi", "2026-12-02T09:01:00.000Z");
    send("m2", "bob", "alice", "hi", "2026-12-02T09:01:00.000Z");
    send("m3", "alice", "bob", "third", "2026-12-02T09:02:00.000Z");
    send("m4", "carol", "alice", "other thread", "2026-12-02T09:03:00.000Z");
    dump();
    const thread = directThreadId("alice", "bob");
    const read = (at: string, member: string, other: string, sequence: number, through: number) => {
      vi.setSystemTime(new Date(at));
      recorder.callEffect(
        "db:channels.markDirectRead",
        {
          commandId: `direct-read:${thread}:${member}:${sequence}`,
          threadId: thread,
          memberId: member,
          sequence,
          updatedAt: at,
          payloadJson: JSON.stringify({ memberId: member, throughSequence: sequence }),
        },
        () => store.markRead(member, other, through),
      );
    };
    const sequences = database.connection
      .prepare(
        "SELECT last_event_sequence AS s FROM projection_direct_messages WHERE thread_id = ? ORDER BY last_event_sequence",
      )
      .all(thread) as { s: number }[];
    read("2026-12-02T10:00:00.000Z", "bob", "alice", sequences[0]?.s ?? 0, sequences[0]?.s ?? 0);
    read("2026-12-02T10:01:00.000Z", "bob", "alice", sequences[2]?.s ?? 0, 9999999);
    dump();
    return { name: "team-chat", steps: recorder.steps };
  } finally {
    vi.useRealTimers();
    close();
  }
}

async function channelRowsScenario(): Promise<Scenario> {
  const { database, close } = await open();
  try {
    const recorder = new Recorder(database);
    const channel = JSON.stringify({ id: "c1", name: "General", archived: false });
    recorder.sql("INSERT INTO projection_channels (channel_id, channel_json) VALUES ('c1', ?)", channel);
    recorder.sql(
      "INSERT INTO projection_channels (channel_id, channel_json) VALUES ('c2', ?)",
      JSON.stringify({ id: "c2", archived: true }),
    );
    const message = (id: string, extra: Record<string, unknown> = {}) =>
      JSON.stringify({
        id,
        channelId: "c1",
        author: { kind: "member", id: "u1", name: "Una" },
        message: { id, text: `héllo ${id}`, author: "user", status: "completed" },
        ...extra,
      });
    for (const [id, sequence, extra] of [
      ["m1", 1, {}],
      ["m2", 2, { deleted: true }],
      ["m3", 3, { deleted: false }],
      ["m4", 4, {}],
    ] as const)
      recorder.sql(
        "INSERT INTO projection_channel_messages (channel_id, message_id, sequence, message_json) VALUES ('c1', ?, ?, ?)",
        id,
        sequence,
        message(id, { sequence, ...extra }),
      );
    for (const id of ["t1", "t2"])
      recorder.sql(
        "INSERT INTO projection_channel_tasks (task_id, channel_id, task_json) VALUES (?, 'c1', ?)",
        id,
        JSON.stringify({ id, state: "queued" }),
      );
    for (const [id, task, agent, state, delivery] of [
      ["a1", "t1", "ag1", "running", "d1"],
      ["a2", "t2", "ag1", "queued", null],
      ["a3", "t2", "ag2", "queued", "d3"],
    ] as const)
      recorder.sql(
        "INSERT INTO projection_channel_assignments (assignment_id, channel_id, task_id, delivery_id, assignment_json) VALUES (?, 'c1', ?, ?, ?)",
        id,
        task,
        delivery,
        JSON.stringify({ id, agentId: agent, state }),
      );
    const SHOWN = "(instr(message_json, '\"deleted\"') = 0 OR json_extract(message_json, '$.deleted') IS NOT 1)";
    const q = (op: string, args: (string | number | null)[], sql: string, mode: "get" | "all") =>
      recorder.call("db:channels.q", { op, args }, () => {
        const statement = database.connection.prepare(sql);
        return mode === "get" ? (statement.get(...args) ?? null) : statement.all(...args);
      });
    q("chGet", ["c1"], "SELECT channel_json FROM projection_channels WHERE channel_id = ?", "get");
    q("chGet", ["nope"], "SELECT channel_json FROM projection_channels WHERE channel_id = ?", "get");
    q("chIds", [], "SELECT channel_id FROM projection_channels ORDER BY rowid", "all");
    q("chExists", ["c2"], "SELECT 1 AS found FROM projection_channels WHERE channel_id = ?", "get");
    q("chExists", ["zz"], "SELECT 1 AS found FROM projection_channels WHERE channel_id = ?", "get");
    const messages = `SELECT message_json FROM projection_channel_messages WHERE channel_id = ? AND sequence < ? AND ${SHOWN} ORDER BY sequence DESC, message_id DESC LIMIT ?`;
    q("chMessages", ["c1", Number.MAX_SAFE_INTEGER, -1], messages, "all");
    q("chMessages", ["c1", 4, 1], messages, "all");
    const one = `SELECT message_json FROM projection_channel_messages WHERE channel_id = ? AND message_id = ? AND ${SHOWN}`;
    q("chMessage", ["c1", "m1"], one, "get");
    q("chMessage", ["c1", "m2"], one, "get");
    q("chMessage", ["c1", "m3"], one, "get");
    q(
      "chTask",
      ["c1", "t1"],
      "SELECT task_json FROM projection_channel_tasks WHERE channel_id = ? AND task_id = ?",
      "get",
    );
    q("chTasks", ["c1"], "SELECT task_json FROM projection_channel_tasks WHERE channel_id = ? ORDER BY rowid", "all");
    q(
      "chAssignments",
      ["c1"],
      "SELECT assignment_json FROM projection_channel_assignments WHERE channel_id = ? ORDER BY rowid",
      "all",
    );
    q(
      "chAgentAssignments",
      ["c1", "ag1"],
      "SELECT assignment_json FROM projection_channel_assignments WHERE channel_id = ? AND json_extract(assignment_json, '$.agentId') = ? ORDER BY rowid",
      "all",
    );
    q(
      "chAssignment",
      ["c1", "a3"],
      "SELECT assignment_json FROM projection_channel_assignments WHERE channel_id = ? AND assignment_id = ?",
      "get",
    );
    q(
      "chAssignmentForDelivery",
      ["d1"],
      "SELECT assignment_json FROM projection_channel_assignments WHERE delivery_id = ?",
      "get",
    );
    q(
      "chAssignmentForDelivery",
      ["none"],
      "SELECT assignment_json FROM projection_channel_assignments WHERE delivery_id = ?",
      "get",
    );
    recorder.dump({
      projection_channels: "SELECT channel_id, channel_json FROM projection_channels ORDER BY channel_id",
      projection_channel_messages:
        "SELECT channel_id, message_id, sequence FROM projection_channel_messages ORDER BY message_id",
    });
    return { name: "channel-rows", steps: recorder.steps };
  } finally {
    close();
  }
}

async function validatorsScenario(): Promise<Scenario> {
  const { database, close } = await open();
  try {
    const recorder = new Recorder(database);
    const base = {
      id: "m1",
      text: "needle",
      createdAt: "2026-07-01T10:00:00.000Z",
      author: "user",
      status: "completed",
    };
    const cases: Record<string, unknown>[] = [];
    const add = (extra: Record<string, unknown>) => cases.push({ ...base, ...extra });
    const addAll = (field: string, values: unknown[]) => {
      for (const value of values) add({ [field]: value });
    };
    const text = (length: number) => "x".repeat(length);
    const mutate = (field: string, good: unknown, edits: [(string | number)[], unknown][]) => {
      add({ [field]: good });
      for (const [path, value] of edits) add({ [field]: withPath(good, path, value) });
    };

    // Top-level fields.
    add({});
    add({ turnId: "t", source: "routine", senderAgentId: "a1", replyToMessageId: null, steered: true, itemType: "x" });
    addAll("turnId", ["", text(128), text(129), 5]);
    addAll("itemType", [text(128), text(129), 5, ""]);
    addAll("source", ["bot", "routine", "system", null]);
    addAll("senderAgentId", ["", text(129), null]);
    addAll("senderMember", [
      { id: "u1", name: "Una" },
      { id: "u1", name: "" },
      { id: "", name: "Una" },
      { id: "u1", name: text(121) },
      { id: "u1" },
      [],
      "x",
      null,
    ]);
    addAll("replyToMessageId", [null, "", "m0", text(129), 3]);
    addAll("steered", [true, false, 1, null]);
    addAll("createdAt", [text(160), text(161), 5]);
    addAll("author", ["bot", "agent", "system", null]);
    addAll("status", ["done", "streaming", "failed", "interrupted"]);
    add({ text: 5 });
    add({ id: "" });
    add({ id: text(129) });
    // Length is UTF-16: 64 astral characters are 128 units, 65 are 130.
    addAll("id", ["😀".repeat(64), "😀".repeat(65)]);

    // Attachments.
    const attachment = {
      id: "f1",
      name: "a.txt",
      size: 12,
      kind: "file",
      mimeType: "text/plain",
      previewKind: "text",
      previewUrl: null,
    };
    addAll("attachments", [
      [attachment],
      [],
      Array.from({ length: 10 }, () => attachment),
      Array.from({ length: 11 }, () => attachment),
      {},
      null,
      [null],
      ["x"],
    ]);
    const attachmentEdits: [string, unknown][] = [
      ["id", ""],
      ["id", undefined],
      ["name", text(255)],
      ["name", text(256)],
      ["size", -1],
      ["size", 0],
      ["size", "1"],
      ["size", 1.5],
      ["kind", "video"],
      ["mimeType", text(256)],
      ["mimeType", text(255)],
      ["previewKind", "video"],
      ["previewKind", "none"],
      ["previewUrl", undefined],
      ["previewUrl", text(2048)],
      ["previewUrl", text(2049)],
      ["previewUrl", 1],
    ];
    for (const [key, value] of attachmentEdits) add({ attachments: [withPath(attachment, [key], value)] });
    addAll("voiceRecording", [attachment, { ...attachment, size: -2 }, null, []]);

    // Delivery and exchange.
    mutate("delivery", { id: "d1", status: "queued", position: 1 }, [
      [["position"], null],
      [["position"], 0],
      [["position"], 1.5],
      [["position"], "1"],
      [["position"], undefined],
      [["status"], "waiting"],
      [["status"], "cancelled"],
      [["id"], ""],
      [["extra"], 1],
    ]);
    addAll("delivery", [null, [], "x"]);
    const exchange = {
      direction: "outgoing",
      messageId: "x1",
      senderAgentId: "a1",
      recipientAgentIds: ["a2", "a3"],
      replyToMessageId: null,
      deliveries: [{ id: "d1", recipientAgentId: "a2", status: "running", position: null, error: null }],
      expectsReply: true,
      senderTaskId: "task1",
    };
    mutate("exchange", exchange, [
      [["direction"], "sideways"],
      [["direction"], "incoming"],
      [["messageId"], ""],
      [["messageId"], undefined],
      [["senderAgentId"], text(129)],
      [["recipientAgentIds"], "a2"],
      [["recipientAgentIds"], Array.from({ length: 32 }, (_, i) => `r${i}`)],
      [["recipientAgentIds"], Array.from({ length: 33 }, (_, i) => `r${i}`)],
      [["recipientAgentIds"], ["a2", ""]],
      [["replyToMessageId"], "m0"],
      [["replyToMessageId"], ""],
      [["replyToMessageId"], undefined],
      [["deliveries"], undefined],
      [["deliveries"], []],
      [["deliveries"], Array.from({ length: 33 }, () => exchange.deliveries[0])],
      [["deliveries"], [null]],
      [["deliveries", 0, "id"], ""],
      [["deliveries", 0, "recipientAgentId"], 1],
      [["deliveries", 0, "status"], "weird"],
      [["deliveries", 0, "position"], 2],
      [["deliveries", 0, "position"], 0],
      [["deliveries", 0, "position"], undefined],
      [["deliveries", 0, "error"], "boom"],
      [["deliveries", 0, "error"], undefined],
      [["deliveries", 0, "error"], 5],
      [["expectsReply"], "yes"],
      [["expectsReply"], false],
      [["expectsReply"], undefined],
      [["senderTaskId"], ""],
      [["senderTaskId"], undefined],
      [["senderTaskId"], 4],
    ]);
    addAll("exchange", [null, [], "x"]);

    // Reactions: every case is `reaction`, the interesting ones are repeated inside `reactions`.
    const emojis = [
      "👍",
      "👎",
      "❤️",
      "❤",
      "😂",
      "🎉",
      "😮",
      "🔥",
      "✅",
      "🚀",
      "💯",
      "👨‍👩‍👧‍👦",
      "👩🏽‍💻",
      "🧑‍🤝‍🧑",
      "🇯🇵",
      "🇯",
      "🇺🇸🇯🇵",
      "🇦🇦",
      "🏳️‍🌈",
      "🏴󠁧󠁢󠁥󠁮󠁧󠁿",
      "1️⃣",
      "1⃣",
      "1",
      "#️⃣",
      "#",
      "*️⃣",
      "9️⃣",
      "👍🏽",
      "👍🏿",
      "👋🏻",
      "🏻",
      "☺",
      "☺️",
      "©",
      "©️",
      "®️",
      "™",
      "™️",
      "↔",
      "↔️",
      "🅰",
      "🅰️",
      "〰️",
      "⭐",
      "⏩",
      "⌚",
      "⌚️",
      "✌",
      "✌🏽",
      "✌️",
      "☝🏽",
      "🫶",
      "🫶🏽",
      "🫱🏻‍🫲🏿",
      "🧔‍♂️",
      "⛹🏽‍♀️",
      "⛹️‍♂️",
      "❤️‍🔥",
      "❤️‍🩹",
      "😮‍💨",
      "🐻‍❄️",
      "🐦‍⬛",
      "🫩",
      "🫆",
      "🧑‍🧑‍🧒‍🧒",
      "👁️‍🗨️",
      "",
      " ",
      "a",
      "ab",
      "👍👎",
      "👍👍",
      "👍 ",
      " 👍",
      "👍a",
      "a👍",
      "👍️",
      "👍‍",
      "‍👍",
      "️",
      "⃣",
      "👨‍💻x",
      "👍🏽🏽",
      "1️⃣1️⃣",
      "❤️❤️",
      "🇯🇵🇯",
      "😀\n",
      "\u{E0067}",
      "I ❤️ U",
      "👍\u{1F3FB}\u{1F3FB}",
    ];
    for (const emoji of emojis) add({ reaction: emoji });
    addAll("reaction", [null, 5, ["👍"]]);
    for (const emoji of emojis.slice(0, 20)) add({ reactions: [{ emoji, actor: { kind: "user" } }] });
    mutate(
      "reactions",
      [
        { emoji: "👍", actor: { kind: "agent", agentId: "a1" } },
        { emoji: "🔥", actor: { kind: "user" } },
      ],
      [
        [[0, "actor", "agentId"], ""],
        [[0, "actor", "agentId"], undefined],
        [[0, "actor", "agentId"], 1],
        [[0, "actor", "kind"], "bot"],
        [[0, "actor", "kind"], "user"],
        [[0, "actor"], "user"],
        [[0, "actor"], undefined],
        [[0, "emoji"], 5],
        [[0, "emoji"], undefined],
        [[1, "emoji"], "👍👎"],
        [[1], null],
      ],
    );
    addAll("reactions", [
      [],
      Array.from({ length: 100 }, () => ({ emoji: "👍", actor: { kind: "user" } })),
      Array.from({ length: 101 }, () => ({ emoji: "👍", actor: { kind: "user" } })),
      "x",
      {},
    ]);

    // Routine, image and video generation.
    const routine = { routineId: "r1", runId: "run1", name: "Daily", scheduledFor: "2026-07-01T00:00:00.000Z" };
    mutate("routine", routine, [
      [["routineId"], ""],
      [["runId"], undefined],
      [["name"], text(80)],
      [["name"], text(81)],
      [["name"], ""],
      [["scheduledFor"], text(161)],
      [["scheduledFor"], text(160)],
    ]);
    addAll("routine", [null, []]);
    const image = { prompt: "p", resolution: "1024x1024", aspectRatio: "square", error: "e" };
    mutate("imageGeneration", image, [
      [["prompt"], undefined],
      [["prompt"], 1],
      [["resolution"], undefined],
      [["resolution"], 1],
      [["aspectRatio"], "wide"],
      [["aspectRatio"], undefined],
      [["error"], undefined],
      [["error"], 1],
    ]);
    addAll("imageGeneration", [null, []]);
    const video = { prompt: "p", aspectRatio: "landscape", durationSeconds: 5, resolution: "720p", error: "e" };
    mutate("videoGeneration", video, [
      [["prompt"], 1],
      [["aspectRatio"], "wide"],
      [["durationSeconds"], 0],
      [["durationSeconds"], -1],
      [["durationSeconds"], 0.5],
      [["durationSeconds"], "5"],
      [["durationSeconds"], undefined],
      [["resolution"], text(40)],
      [["resolution"], text(41)],
      [["resolution"], 1],
      [["error"], 2],
    ]);

    // Question prompts.
    const question = {
      id: "q1",
      header: "H",
      question: "Q?",
      detail: "d",
      isSecret: false,
      multiSelect: true,
      options: [
        { label: "A", description: "a" },
        { label: "B", description: "" },
      ],
    };
    const prompt = { requestId: "req1", questions: [question], resolution: null };
    mutate("questionPrompt", prompt, [
      [["requestId"], 7],
      [["requestId"], 7.5],
      [["requestId"], ""],
      [["requestId"], null],
      [["requestId"], undefined],
      [["requestId"], text(129)],
      [["questions"], []],
      [["questions"], Array.from({ length: 32 }, () => question)],
      [["questions"], Array.from({ length: 33 }, () => question)],
      [["questions"], [null]],
      [["questions"], "x"],
      [["questions", 0, "id"], ""],
      [["questions", 0, "id"], text(129)],
      [["questions", 0, "header"], text(120)],
      [["questions", 0, "header"], text(121)],
      [["questions", 0, "question"], text(2001)],
      [["questions", 0, "detail"], text(2001)],
      [["questions", 0, "detail"], undefined],
      [["questions", 0, "detail"], 1],
      [["questions", 0, "isSecret"], undefined],
      [["questions", 0, "isSecret"], "no"],
      [["questions", 0, "multiSelect"], "x"],
      [["questions", 0, "multiSelect"], undefined],
      [["questions", 0, "options"], null],
      [["questions", 0, "options"], undefined],
      [["questions", 0, "options"], []],
      [["questions", 0, "options"], "x"],
      [["questions", 0, "options"], Array.from({ length: 5 }, () => ({ label: "A", description: "" }))],
      [["questions", 0, "options"], Array.from({ length: 6 }, () => ({ label: "A", description: "" }))],
      [["questions", 0, "options", 0, "label"], text(121)],
      [["questions", 0, "options", 0, "description"], text(2001)],
      [["questions", 0, "options", 0, "description"], undefined],
      [["questions", 0, "options", 1], null],
      [["resolution"], undefined],
      [["resolution"], { status: "cancelled" }],
      [["resolution"], { status: "expired" }],
      [["resolution"], { status: "other" }],
      [["resolution"], "x"],
      [["resolution"], { status: "answered", responses: {} }],
      [["resolution"], { status: "answered" }],
      [["resolution"], { status: "answered", responses: [] }],
      [["resolution"], { status: "answered", responses: { q1: { status: "skipped" } } }],
      [["resolution"], { status: "answered", responses: { q1: { status: "answered" } } }],
      [["resolution"], { status: "answered", responses: { q1: { status: "answered", answers: ["a", "b"] } } }],
      [["resolution"], { status: "answered", responses: { q1: { status: "answered", answers: ["a", 1] } } }],
      [["resolution"], { status: "answered", responses: { q1: { status: "answered", answers: "a" } } }],
      [["resolution"], { status: "answered", responses: { q1: { status: "done" } } }],
      [["resolution"], { status: "answered", responses: { q1: null } }],
    ]);
    addAll("questionPrompt", [null, []]);

    // Plan.
    const plan = { explanation: "why", steps: [{ id: "s1", text: "do", activeText: "doing", status: "inProgress" }] };
    mutate("plan", plan, [
      [["explanation"], null],
      [["explanation"], undefined],
      [["explanation"], text(2000)],
      [["explanation"], text(2001)],
      [["explanation"], 1],
      [["steps"], []],
      [["steps"], undefined],
      [["steps"], Array.from({ length: 100 }, () => plan.steps[0])],
      [["steps"], Array.from({ length: 101 }, () => plan.steps[0])],
      [["steps"], [null]],
      [["steps", 0, "id"], ""],
      [["steps", 0, "text"], text(2001)],
      [["steps", 0, "activeText"], undefined],
      [["steps", 0, "activeText"], text(2001)],
      [["steps", 0, "status"], "done"],
      [["steps", 0, "status"], "pending"],
      [["steps", 0, "status"], undefined],
    ]);
    addAll("plan", [null, []]);

    // Subagents.
    const subagent = {
      id: "sa1",
      title: "T",
      agentType: "explore",
      prompt: "p",
      status: "running",
      startedAt: "2026-07-01T00:00:00.000Z",
      endedAt: null,
      steps: [{ id: "st1", kind: "read", text: "t" }],
      error: null,
      background: true,
      taskId: "task1",
    };
    mutate(
      "subagents",
      [subagent],
      [
        [[0, "id"], ""],
        [[0, "title"], text(300)],
        [[0, "title"], text(301)],
        [[0, "agentType"], null],
        [[0, "agentType"], text(81)],
        [[0, "agentType"], undefined],
        [[0, "prompt"], text(2001)],
        [[0, "prompt"], undefined],
        [[0, "status"], "paused"],
        [[0, "status"], "stopped"],
        [[0, "startedAt"], text(161)],
        [[0, "endedAt"], "x"],
        [[0, "endedAt"], text(161)],
        [[0, "endedAt"], undefined],
        [[0, "steps"], Array.from({ length: 40 }, () => subagent.steps[0])],
        [[0, "steps"], Array.from({ length: 41 }, () => subagent.steps[0])],
        [[0, "steps"], undefined],
        [[0, "steps", 0, "id"], ""],
        [[0, "steps", 0, "kind"], "dance"],
        [[0, "steps", 0, "kind"], "web"],
        [[0, "steps", 0, "text"], text(500)],
        [[0, "steps", 0, "text"], text(501)],
        [[0, "error"], "e"],
        [[0, "error"], text(501)],
        [[0, "error"], undefined],
        [[0, "background"], false],
        [[0, "background"], undefined],
        [[0, "taskId"], ""],
        [[0, "taskId"], undefined],
        [[0], null],
      ],
    );
    addAll("subagents", [
      [],
      Array.from({ length: 24 }, () => subagent),
      Array.from({ length: 25 }, () => subagent),
      {},
      null,
    ]);

    // Memory changes, instruction changes, skill suggestions.
    const memory = { memoryId: "mem1", action: "updated", text: "t", previousText: "p" };
    mutate(
      "memoryChanges",
      [memory],
      [
        [[0, "memoryId"], ""],
        [[0, "action"], "deleted"],
        [[0, "action"], "notChanged"],
        [[0, "text"], text(500)],
        [[0, "text"], text(501)],
        [[0, "previousText"], text(501)],
        [[0, "previousText"], undefined],
        [[0], null],
      ],
    );
    addAll("memoryChanges", [
      [],
      Array.from({ length: 50 }, () => memory),
      Array.from({ length: 51 }, () => memory),
      {},
      null,
    ]);
    mutate("instructionsChange", { before: "a", after: "b" }, [
      [["before"], text(32000)],
      [["before"], text(32001)],
      [["after"], text(32001)],
      [["after"], undefined],
      [["before"], 1],
    ]);
    addAll("instructionsChange", [null, []]);
    addAll("skillSuggestion", [
      { name: "S" },
      { name: "" },
      { name: "  \t" },
      { name: " ﻿" },
      { name: "\u0085" },
      { name: text(200) },
      { name: text(201) },
      { name: 1 },
      {},
      null,
    ]);

    // Trace.
    const traceStep = {
      id: "ts1",
      kind: "tool",
      text: "t",
      command: "c",
      recipientAgentIds: ["a1"],
      startedAt: "2026-07-01T00:00:00.000Z",
      endedAt: null,
      failed: true,
      error: "e",
      activity: "editing",
      targets: ["a.ts"],
    };
    const trace = {
      startedAt: "2026-07-01T00:00:00.000Z",
      endedAt: "2026-07-01T00:01:00.000Z",
      steps: [traceStep],
      tokens: 10,
      cachedInput: 5,
      costUsd: 0.25,
    };
    const traceEdits: [(string | number)[], unknown][] = [
      [["startedAt"], text(161)],
      [["startedAt"], undefined],
      [["endedAt"], null],
      [["endedAt"], undefined],
      [["endedAt"], text(161)],
      [["steps"], []],
      [["steps"], undefined],
      [["steps"], Array.from({ length: 500 }, () => traceStep)],
      [["steps"], Array.from({ length: 501 }, () => traceStep)],
      [["steps"], [null]],
      [["tokens"], undefined],
      [["tokens"], 0],
      [["tokens"], -1],
      [["tokens"], 1.5],
      [["tokens"], "1"],
      [["tokens"], 9007199254740991],
      [["tokens"], 9007199254740992],
      [["cachedInput"], -1],
      [["cachedInput"], 2.5],
      [["costUsd"], null],
      [["costUsd"], undefined],
      [["costUsd"], 0],
      [["costUsd"], -0.01],
      [["costUsd"], "1"],
      [["costUsd"], 1e300],
      [["steps", 0, "id"], ""],
      [["steps", 0, "kind"], "message"],
      [["steps", 0, "kind"], "dance"],
      [["steps", 0, "text"], text(500)],
      [["steps", 0, "text"], text(501)],
      [["steps", 0, "command"], text(501)],
      [["steps", 0, "error"], text(501)],
      [["steps", 0, "recipientAgentIds"], undefined],
      [["steps", 0, "recipientAgentIds"], Array.from({ length: 32 }, (_, i) => `r${i}`)],
      [["steps", 0, "recipientAgentIds"], Array.from({ length: 33 }, (_, i) => `r${i}`)],
      [["steps", 0, "recipientAgentIds"], [""]],
      [["steps", 0, "recipientAgentIds"], "a"],
      [["steps", 0, "startedAt"], undefined],
      [["steps", 0, "startedAt"], text(161)],
      [["steps", 0, "endedAt"], undefined],
      [["steps", 0, "endedAt"], "x"],
      [["steps", 0, "failed"], false],
      [["steps", 0, "failed"], undefined],
      [["steps", 0, "activity"], text(32)],
      [["steps", 0, "activity"], text(33)],
      [["steps", 0, "activity"], "flying"],
      [["steps", 0, "activity"], 1],
      [["steps", 0, "targets"], Array.from({ length: 16 }, () => "t")],
      [["steps", 0, "targets"], Array.from({ length: 17 }, () => "t")],
      [["steps", 0, "targets"], [text(501)]],
      [["steps", 0, "targets"], [1]],
      [["steps", 0, "targets"], "t"],
    ];
    add({ trace });
    for (const [path, value] of traceEdits) add({ trace: withPath(trace, path, value) });
    addAll("trace", [null, [], "x", {}]);

    // UI blocks.
    const confirm = {
      type: "confirm",
      title: "Deploy?",
      danger: true,
      confirmHold: 500,
      preview: "p",
      actions: [
        { id: "yes", label: "Yes", style: "primary", confirm: true },
        { id: "no", label: "No" },
      ],
      fields: [
        { label: "Env", select: "env", options: ["prod", "stage"] },
        { label: "Note", value: "hi" },
      ],
    };
    const quick = {
      type: "quick_replies",
      title: "Pick",
      options: [
        { id: "a", label: "A" },
        { id: "b", label: "B" },
      ],
      allowText: true,
    };
    const choice = {
      type: "choice",
      title: "Choose",
      multiple: false,
      submit: "Go",
      options: [
        { id: "a", label: "A", meta: "m", selected: true },
        { id: "b", label: "B" },
      ],
    };
    const form = {
      type: "form",
      title: "Form",
      submit: "Send",
      fields: [
        { id: "name", kind: "text", label: "Name", required: true, placeholder: "n", value: "v" },
        { id: "pw", kind: "text", label: "PW", secret: true, required: true },
        { id: "bio", kind: "textarea", label: "Bio" },
        { id: "color", kind: "select", label: "Color", options: ["Red", "Blue"], value: "Red" },
        { id: "when", kind: "date", label: "When", value: "2024-02-29" },
        { id: "size", kind: "segmented", options: ["S", "M"] },
      ],
    };
    const pending = { status: "pending" };
    const ui = (spec: unknown, state: unknown = pending, extra: Record<string, unknown> = {}) => ({
      version: 1,
      blockId: "b1",
      spec,
      state,
      ...extra,
    });
    const specCase = (block: Record<string, unknown>, path: (string | number)[], value: unknown) =>
      add({ uiBlock: withPath(block, ["spec", ...path], value) });
    const stateCase = (block: Record<string, unknown>, path: (string | number)[], value: unknown) =>
      add({ uiBlock: withPath(block, ["state", ...path], value) });
    for (const spec of [confirm, quick, choice, form]) add({ uiBlock: ui(spec) });
    // Top level of the block.
    for (const [key, value] of [
      ["version", 2],
      ["version", 1.0],
      ["version", "1"],
      ["version", undefined],
      ["blockId", ""],
      ["blockId", "_x"],
      ["blockId", "botId"],
      ["blockId", "senderBotId"],
      ["blockId", "a b"],
      ["blockId", "é"],
      ["blockId", text(64)],
      ["blockId", text(65)],
      ["blockId", "a.b:c-d_e"],
      ["state", undefined],
      ["state", null],
      ["spec", undefined],
      ["spec", null],
      ["spec", { type: "carousel" }],
      ["spec", []],
      ["apiKey", true],
      ["location", true],
    ] as const)
      add({ uiBlock: withPath(ui(form), [key], value) });
    // Confirm spec.
    const confirmEdits: [(string | number)[], unknown][] = [
      [["title"], ""],
      [["title"], "  "],
      [["title"], text(200)],
      [["title"], text(201)],
      [["title"], 1],
      [["actions"], []],
      [["actions"], undefined],
      [["actions"], Array.from({ length: 5 }, (_, i) => ({ id: `a${i}`, label: `L${i}` }))],
      [["actions"], Array.from({ length: 4 }, (_, i) => ({ id: `a${i}`, label: `L${i}` }))],
      [["actions", 1, "id"], "yes"],
      [["actions", 1, "label"], " YES "],
      [["actions", 1, "label"], "Ja"],
      [["actions", 0, "id"], "_hidden"],
      [["actions", 0, "id"], "a b"],
      [["actions", 0, "label"], " "],
      [["actions", 0, "label"], text(121)],
      [["actions", 0, "style"], "bold"],
      [["actions", 0, "style"], "ghost"],
      [["actions", 0, "style"], undefined],
      [["actions", 0, "style"], null],
      [["actions", 0, "confirm"], "yes"],
      [["actions", 0, "confirm"], undefined],
      [["actions", 1], null],
      [["danger"], "yes"],
      [["danger"], undefined],
      [["danger"], null],
      [["confirmHold"], 399],
      [["confirmHold"], 400],
      [["confirmHold"], 3000],
      [["confirmHold"], 3001],
      [["confirmHold"], 500.5],
      [["confirmHold"], "500"],
      [["confirmHold"], null],
      [["confirmHold"], undefined],
      [["fields"], []],
      [["fields"], null],
      [["fields"], undefined],
      [["fields"], Array.from({ length: 8 }, (_, i) => ({ label: "L", value: `v${i}` }))],
      [["fields"], Array.from({ length: 9 }, (_, i) => ({ label: "L", value: `v${i}` }))],
      [["fields", 0, "select"], "action"],
      [["fields", 0, "select"], "_x"],
      [["fields", 0, "select"], null],
      [["fields", 0, "label"], ""],
      [["fields", 0, "options"], []],
      [
        ["fields", 0, "options"],
        ["a", " A "],
      ],
      [
        ["fields", 0, "options"],
        ["a", "b"],
      ],
      [["fields", 0, "options"], [" "]],
      [["fields", 0, "options"], Array.from({ length: 50 }, (_, i) => `o${i}`)],
      [["fields", 0, "options"], Array.from({ length: 51 }, (_, i) => `o${i}`)],
      [["fields", 0, "options"], undefined],
      [["fields", 0, "options"], [text(121)]],
      [["fields", 1, "value"], ""],
      [["fields", 1, "value"], text(2000)],
      [["fields", 1, "value"], text(2001)],
      [["fields", 1, "value"], 1],
      [["fields", 1, "value"], undefined],
      [["fields", 1], "x"],
      [
        ["fields"],
        [
          { label: "A", select: "s", options: ["x"] },
          { label: "B", select: "s", options: ["y"] },
        ],
      ],
      [["preview"], ""],
      [["preview"], "  "],
      [["preview"], text(8000)],
      [["preview"], text(8001)],
      [["preview"], 1],
      [["preview"], undefined],
      [["preview"], null],
    ];
    for (const [path, value] of confirmEdits) specCase(ui(confirm), path, value);
    // Quick replies.
    const quickEdits: [(string | number)[], unknown][] = [
      [["options"], []],
      [["options"], undefined],
      [["options"], Array.from({ length: 8 }, (_, i) => ({ id: `a${i}`, label: `L${i}` }))],
      [["options"], Array.from({ length: 9 }, (_, i) => ({ id: `a${i}`, label: `L${i}` }))],
      [["options", 1, "id"], "a"],
      [["options", 1, "label"], " a "],
      [["options", 0, "label"], ""],
      [["options", 0, "id"], "_t"],
      [["options", 0], null],
      [["title"], undefined],
      [["title"], ""],
      [["title"], text(201)],
      [["title"], null],
      [["allowText"], 1],
      [["allowText"], undefined],
    ];
    for (const [path, value] of quickEdits) specCase(ui(quick), path, value);
    // Choice.
    const choiceEdits: [(string | number)[], unknown][] = [
      [["title"], ""],
      [["multiple"], true],
      [["multiple"], undefined],
      [["multiple"], 1],
      [["options", 1, "selected"], true],
      [["options", 1, "selected"], false],
      [["multiple"], undefined],
      [["options", 0, "meta"], text(60)],
      [["options", 0, "meta"], text(61)],
      [["options", 0, "meta"], ""],
      [["options", 0, "selected"], "yes"],
      [["options"], []],
      [["options"], Array.from({ length: 20 }, (_, i) => ({ id: `a${i}`, label: `L${i}` }))],
      [["options"], Array.from({ length: 21 }, (_, i) => ({ id: `a${i}`, label: `L${i}` }))],
      [["options", 1, "id"], "a"],
      [["options", 1, "label"], "a"],
      [["submit"], ""],
      [["submit"], text(120)],
      [["submit"], text(121)],
      [["submit"], undefined],
    ];
    for (const [path, value] of choiceEdits) specCase(ui(choice), path, value);
    specCase(ui({ ...choice, multiple: true }), ["options", 1, "selected"], true);
    // Form fields.
    const formEdits: [(string | number)[], unknown][] = [
      [["fields"], []],
      [["fields"], undefined],
      [["fields"], Array.from({ length: 20 }, (_, i) => ({ id: `f${i}`, kind: "text", label: "L" }))],
      [["fields"], Array.from({ length: 21 }, (_, i) => ({ id: `f${i}`, kind: "text", label: "L" }))],
      [["fields", 1, "id"], "name"],
      [["fields", 0, "id"], "_p"],
      [["fields", 0, "kind"], "number"],
      [["fields", 0, "kind"], undefined],
      [["fields", 0, "label"], ""],
      [["fields", 0, "label"], undefined],
      [["fields", 0, "required"], "y"],
      [["fields", 0, "required"], false],
      [["fields", 0, "placeholder"], ""],
      [["fields", 0, "placeholder"], text(121)],
      [["fields", 0, "value"], ""],
      [["fields", 0, "value"], text(8000)],
      [["fields", 0, "value"], text(8001)],
      [["fields", 0, "value"], 1],
      [["fields", 0, "secret"], true],
      [["fields", 0, "secret"], false],
      [["fields", 0, "secret"], "x"],
      [["fields", 1, "secret"], false],
      [["fields", 1, "value"], "pw"],
      [["fields", 2, "secret"], true],
      [["fields", 2, "secret"], false],
      [["fields", 3, "options"], []],
      [
        ["fields", 3, "options"],
        ["Red", "red"],
      ],
      [["fields", 3, "options"], Array.from({ length: 50 }, (_, i) => `o${i}`)],
      [["fields", 3, "options"], Array.from({ length: 51 }, (_, i) => `o${i}`)],
      [["fields", 3, "value"], "Green"],
      [["fields", 3, "value"], "red"],
      [["fields", 3, "value"], 1],
      [["fields", 3, "value"], undefined],
      [["fields", 3, "label"], undefined],
      [["fields", 3, "label"], ""],
      [
        ["fields", 5, "options"],
        ["a", "b", "c", "d", "e", "f"],
      ],
      [
        ["fields", 5, "options"],
        ["a", "b", "c", "d", "e", "f", "g"],
      ],
      [["fields", 5, "value"], "S"],
      [["fields", 5, "value"], "L"],
      [["fields", 4, "value"], "2023-02-29"],
      [["fields", 4, "value"], "2024-02-30"],
      [["fields", 4, "value"], "2024-2-9"],
      [["fields", 4, "value"], "2024-13-01"],
      [["fields", 4, "value"], "2024-00-10"],
      [["fields", 4, "value"], "2024-04-31"],
      [["fields", 4, "value"], "2024-04-30"],
      [["fields", 4, "value"], "0000-02-29"],
      [["fields", 4, "value"], "1900-02-29"],
      [["fields", 4, "value"], "2000-02-29"],
      [["fields", 4, "value"], "２０２４-01-01"],
      [["fields", 4, "value"], "2024-01-01 "],
      [["fields", 4, "value"], "2024-01-01T00:00:00Z"],
      [["fields", 4, "value"], 20240101],
      [["fields", 4, "value"], undefined],
      [["fields", 4, "label"], undefined],
      [["title"], undefined],
      [["submit"], text(121)],
      [["submit"], ""],
    ];
    for (const [path, value] of formEdits) specCase(ui(form), path, value);
    // Spec size cap: 64000 JSON characters.
    const bigField = (i: number) => ({
      id: `f${i}`,
      kind: "select",
      label: "L",
      options: Array.from({ length: 50 }, (_, j) => `${i}-${j}-${"o".repeat(70)}`),
    });
    add({ uiBlock: ui({ ...form, fields: Array.from({ length: 20 }, (_, i) => bigField(i)) }) });
    add({ uiBlock: ui({ ...form, fields: Array.from({ length: 10 }, (_, i) => bigField(i)) }) });
    // State.
    const states: [string, unknown, unknown][] = [
      [
        "confirm",
        confirm,
        {
          status: "answered",
          response: { actionId: "yes", values: { env: "prod" } },
          respondedBy: { id: "u1", name: "Una" },
          respondedAt: "2026-07-01T00:00:00.000Z",
          outcome: "Yes",
        },
      ],
      ["confirm", confirm, { status: "answered", response: { actionId: "yes" } }],
      ["confirm", confirm, { status: "answered", response: { actionId: "maybe" } }],
      ["confirm", confirm, { status: "answered", response: { actionId: "yes", values: { env: "dev" } } }],
      ["confirm", confirm, { status: "answered", response: { actionId: "yes", values: { other: "prod" } } }],
      ["confirm", confirm, { status: "answered", response: { actionId: "yes", values: { env: "prod", extra: "x" } } }],
      ["confirm", confirm, { status: "answered", response: { actionId: "yes", values: [] } }],
      ["confirm", confirm, { status: "answered", response: { actionId: "yes", values: { env: ["prod"] } } }],
      ["confirm", confirm, { status: "answered", response: { actionId: "yes", text: "x" } }],
      ["confirm", confirm, { status: "answered", response: { actionId: "_text", text: "free" } }],
      ["confirm", confirm, { status: "answered", response: { actionId: "_text", text: "  " } }],
      ["confirm", confirm, { status: "answered", response: { actionId: "_text" } }],
      ["confirm", confirm, { status: "answered", response: { actionId: "_text", text: "t", values: {} } }],
      ["confirm", confirm, { status: "answered", response: { actionId: "_text", text: text(8000) } }],
      ["confirm", confirm, { status: "answered", response: { actionId: "_text", text: text(8001) } }],
      ["confirm", confirm, { status: "answered", response: { actionId: 1 } }],
      ["confirm", confirm, { status: "answered", response: null }],
      ["confirm", confirm, { status: "answered" }],
      ["confirm", confirm, { status: "pending", response: { actionId: "no" } }],
      ["confirm", confirm, { status: "expired" }],
      ["confirm", confirm, { status: "closed", outcome: "done" }],
      ["confirm", confirm, { status: "open" }],
      ["confirm", confirm, { status: "pending", respondedBy: { id: "", name: "n" } }],
      ["confirm", confirm, { status: "pending", respondedBy: { id: "u", name: text(121) } }],
      ["confirm", confirm, { status: "pending", respondedBy: { id: "u", name: "" } }],
      ["confirm", confirm, { status: "pending", respondedBy: null }],
      ["confirm", confirm, { status: "pending", respondedAt: "" }],
      ["confirm", confirm, { status: "pending", respondedAt: " " }],
      ["confirm", confirm, { status: "pending", respondedAt: text(160) }],
      ["confirm", confirm, { status: "pending", respondedAt: text(161) }],
      ["confirm", confirm, { status: "pending", outcome: text(300) }],
      ["confirm", confirm, { status: "pending", outcome: text(301) }],
      ["confirm", confirm, { status: "pending", outcome: "" }],
      [
        "confirm",
        confirm,
        { status: "pending", autoAnswer: { actionId: "yes", at: "2026-07-01T00:00:00.000Z", done: true } },
      ],
      ["confirm", confirm, { status: "pending", autoAnswer: { actionId: "zzz", at: "2026-07-01T00:00:00.000Z" } }],
      [
        "confirm",
        confirm,
        { status: "pending", autoAnswer: { actionId: "yes", at: "2026-07-01T00:00:00.000Z", done: "y" } },
      ],
      ["confirm", confirm, { status: "pending", autoAnswer: { actionId: "yes" } }],
      ["confirm", confirm, { status: "pending", autoAnswer: null }],
      ["quick", quick, { status: "answered", response: { actionId: "a" } }],
      ["quick", quick, { status: "answered", response: { actionId: "z" } }],
      ["quick", quick, { status: "answered", response: { actionId: "a", values: {} } }],
      ["quick", quick, { status: "answered", response: { actionId: "_text", text: "other" } }],
      ["quick", quick, { status: "pending", autoAnswer: { actionId: "a", at: "2026-07-01T00:00:00.000Z" } }],
      ["choice", choice, { status: "answered", response: { actionId: "submit", values: { selected: ["a"] } } }],
      ["choice", choice, { status: "answered", response: { actionId: "submit", values: { selected: ["a", "b"] } } }],
      ["choice", choice, { status: "answered", response: { actionId: "submit", values: { selected: [] } } }],
      ["choice", choice, { status: "answered", response: { actionId: "submit", values: { selected: ["z"] } } }],
      ["choice", choice, { status: "answered", response: { actionId: "submit", values: { selected: "a" } } }],
      ["choice", choice, { status: "answered", response: { actionId: "submit", values: { other: ["a"] } } }],
      [
        "choice",
        choice,
        { status: "answered", response: { actionId: "submit", values: { selected: ["a"], extra: ["b"] } } },
      ],
      ["choice", choice, { status: "answered", response: { actionId: "submit" } }],
      ["choice", choice, { status: "answered", response: { actionId: "a", values: { selected: ["a"] } } }],
      [
        "choice",
        { ...choice, multiple: true },
        { status: "answered", response: { actionId: "submit", values: { selected: ["a", "b"] } } },
      ],
      [
        "choice",
        { ...choice, multiple: true },
        { status: "answered", response: { actionId: "submit", values: { selected: ["a", "a"] } } },
      ],
      [
        "choice",
        { ...choice, multiple: true },
        { status: "answered", response: { actionId: "submit", values: { selected: ["a", "b", "a"] } } },
      ],
      [
        "form",
        form,
        {
          status: "answered",
          response: {
            actionId: "submit",
            values: { name: "Una", color: "Blue", when: "2024-02-29", size: "M", bio: "b" },
          },
        },
      ],
      ["form", form, { status: "answered", response: { actionId: "submit", values: { name: "Una", pw: "secret" } } }],
      ["form", form, { status: "answered", response: { actionId: "submit", values: { name: "Una", pw: "" } } }],
      ["form", form, { status: "answered", response: { actionId: "submit", values: { name: "Una", pw: 5 } } }],
      ["form", form, { status: "answered", response: { actionId: "submit", values: {} } }],
      ["form", form, { status: "answered", response: { actionId: "submit" } }],
      ["form", form, { status: "answered", response: { actionId: "submit", values: { name: "" } } }],
      ["form", form, { status: "answered", response: { actionId: "submit", values: { name: null } } }],
      ["form", form, { status: "answered", response: { actionId: "submit", values: { name: "Una", color: "Green" } } }],
      ["form", form, { status: "answered", response: { actionId: "submit", values: { name: "Una", color: "" } } }],
      [
        "form",
        form,
        { status: "answered", response: { actionId: "submit", values: { name: "Una", when: "2023-02-29" } } },
      ],
      ["form", form, { status: "answered", response: { actionId: "submit", values: { name: "Una", when: "" } } }],
      ["form", form, { status: "answered", response: { actionId: "submit", values: { name: "Una", size: "L" } } }],
      ["form", form, { status: "answered", response: { actionId: "submit", values: { name: "Una", nope: "x" } } }],
      ["form", form, { status: "answered", response: { actionId: "submit", values: { name: text(8000) } } }],
      ["form", form, { status: "answered", response: { actionId: "submit", values: { name: text(8001) } } }],
      ["form", form, { status: "answered", response: { actionId: "submit", values: { name: "Una", bio: ["a"] } } }],
      ["form", form, { status: "answered", response: { actionId: "other", values: { name: "Una" } } }],
      ["form", form, { status: "answered", response: { actionId: "_text", text: "free" } }],
      [
        "form",
        {
          ...form,
          fields: [
            { id: "a", kind: "text", label: "A" },
            { id: "b", kind: "text", label: "B" },
            { id: "c", kind: "text", label: "C" },
          ],
        },
        {
          status: "answered",
          response: { actionId: "submit", values: { a: text(8000), b: text(8000), c: text(8000) } },
        },
      ],
      [
        "form",
        {
          ...form,
          fields: [
            { id: "a", kind: "text", label: "A" },
            { id: "b", kind: "text", label: "B" },
          ],
        },
        { status: "answered", response: { actionId: "submit", values: { a: text(8000), b: text(7900) } } },
      ],
    ];
    for (const [, spec, state] of states) add({ uiBlock: ui(spec, state) });
    // autoAnswer dates (Date.parse finiteness).
    for (const at of [
      "2026-07-01T00:00:00.000Z",
      "2026-07-01",
      "2026",
      "2026-07",
      "2026-07-01T10:00",
      "2026-07-01T10:00:00",
      "2026-07-01T10:00Z",
      "2026-07-01T10:00:00+02:00",
      "2026-07-01T10:00:00+0200",
      "2026-07-01T10:00:00.5Z",
      "2026-07-01T10:00:00.123456Z",
      "2026-07-01T24:00:00Z",
      "2026-07-01T24:00:01Z",
      "2026-07-01T25:00:00Z",
      "2026-07-01T10:60:00Z",
      "2026-07-01T10:00:60Z",
      "2026-07-01T10:00:00+24:00",
      "2026-02-30",
      "2026-02-31T00:00:00Z",
      "2026-02-32",
      "2026-04-31",
      "2026-13-01",
      "2026-00-01",
      "2026-01-00",
      "+002026-07-01T00:00:00Z",
      "-000001-01-01T00:00:00Z",
      "-000000-01-01T00:00:00Z",
      "+275760-09-13T00:00:00.000Z",
      "+275760-09-13T00:00:00.001Z",
      "-271821-04-20T00:00:00.000Z",
      "-271821-04-19T23:59:59.999Z",
      "0000-01-01T00:00:00Z",
      "2026-07-01t10:00:00z",
      "2026-07-01 10:00",
      "2026-07-01T10",
      "2026-07-01T",
      "20260701",
      "garbage",
      "tomorrow",
      "x2026",
    ])
      stateCase(ui(confirm), ["autoAnswer"], { actionId: "yes", at });
    // Vault requests.
    const vaultBase = ui(form);
    for (const vault of [
      { kind: "login" },
      { kind: "card", saved: { id: "s1", name: "Visa", brand: "visa", last4: "4242" } },
      { kind: "contact", saved: { id: "s1", name: "" } },
      { kind: "other" },
      { kind: "login", saved: { id: "", name: "x" } },
      { kind: "login", saved: { id: "s1", name: text(512) } },
      { kind: "login", saved: { id: "s1", name: text(513) } },
      { kind: "card", saved: { id: "s1", name: "n", brand: "diners" } },
      { kind: "card", saved: { id: "s1", name: "n", last4: "123" } },
      { kind: "card", saved: { id: "s1", name: "n", last4: "12345" } },
      { kind: "card", saved: { id: "s1", name: "n", last4: "12a4" } },
      { kind: "card", saved: { id: "s1", name: "n", last4: 1234 } },
      { kind: "card", saved: null },
      { kind: "card", saved: [] },
      null,
      [],
    ])
      add({ uiBlock: withPath(vaultBase, ["vault"], vault) });
    for (const spec of [confirm, quick, choice]) add({ uiBlock: ui(spec, pending, { vault: { kind: "login" } }) });

    cases.forEach((value, index) => {
      const threadId = `v${String(index).padStart(3, "0")}`;
      recorder.sql(
        "INSERT INTO projection_threads (thread_id, agent_id, title, active_turn_id, created_at, updated_at, last_event_sequence) VALUES (?, 'ag', 'T', NULL, ?, ?, 0)",
        threadId,
        "2026-07-01T00:00:00.000Z",
        "2026-07-01T00:00:00.000Z",
      );
      recorder.sql(
        `INSERT INTO projection_thread_messages
          (thread_id, message_id, turn_id, author, status, item_type, created_at, ordinal, message_json, last_event_sequence)
         VALUES (?, 'm1', 't', 'user', 'completed', NULL, ?, 0, ?, 0)`,
        threadId,
        String(value.createdAt).slice(0, 200),
        JSON.stringify(value),
      );
      recorder.call("db:threads.messagesContaining", { threadId, quote: "needle", limit: 5 }, () =>
        database.threadMessagesContaining(threadId, "needle", 5),
      );
      if (value.trace !== undefined)
        recorder.call("db:threads.history.turnTrace", { threadId, turnId: "t" }, () =>
          database.readTurnTrace(threadId, "t"),
        );
    });
    // A message the writer-side reads (`history.read`) decode too.
    recorder.call("db:threads.history.read", { agentId: "ag", threadId: "v000", selection: { limit: 10 } }, () =>
      database.readAgentHistory("ag", "v000", { limit: 10 } as never),
    );
    return { name: "validators", steps: recorder.steps };
  } finally {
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
    await validatorsScenario(),
    await routinesScenario(),
    await routineWebhooksScenario(),
    await routineStartupScenario(),
    await routineExtrasScenario(),
    await mcpScenario(),
    await workflowsScenario(),
    await workflowRunsScenario(),
    await workflowGithubScenario(),
    await channelReadsScenario(),
    await teamChatScenario(),
    await channelRowsScenario(),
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
