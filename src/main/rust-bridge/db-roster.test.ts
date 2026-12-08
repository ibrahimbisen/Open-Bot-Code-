// @vitest-environment node
// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: test agents are partial summaries; replies are plain JSON.
// biome-ignore-all lint/plugin: generic JSON rows.
// CODEBOT_RUST_DB_ROSTER on: `CodeBotDatabase` roster calls go through the real `codebot-main-db` helper on a temp
// folder, while the TS connection stays open on the same file. The same calls on a pure-TS database must give the same
// answers and the same projection rows. Skipped when the helper is not built (`cargo build -p codebot-db`).
import { existsSync, mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { Effect } from "effect";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { CodeBotDatabase } from "../../backend/codebot-database";
import { setAgentRosterBackendFactory } from "../../backend/database/agent-roster-backend";
import { RustAgentRoster } from "./db-roster";
import { createSyncRustDb, resolveMainDbBinary, type SyncRustDb } from "./db-sync";

const binary = resolveMainDbBinary();

const agent = (id: string, name: string, extra: Record<string, unknown> = {}) =>
  ({ id, name, model: "gpt-5", threadId: `thread-${id}`, updatedAt: "2026-04-01T08:00:00.000Z", ...extra }) as never;

function rows(database: CodeBotDatabase) {
  const q = (sql: string) => database.connection.prepare(sql).all();
  return {
    agents: q("SELECT agent_id, thread_id, model, sort_order, agent_json FROM projection_agents ORDER BY agent_id"),
    threads: q("SELECT thread_id, agent_id, title FROM projection_threads ORDER BY thread_id"),
    events: q(
      "SELECT aggregate_type, aggregate_id, event_type, payload_json FROM orchestration_events ORDER BY sequence",
    ),
  };
}

describe.skipIf(!existsSync(binary))("roster callers on the Rust database (CODEBOT_RUST_DB_ROSTER)", () => {
  let dirs: string[] = [];
  let helper: SyncRustDb;
  let plain: CodeBotDatabase;
  let routed: CodeBotDatabase;

  beforeAll(async () => {
    dirs = [mkdtempSync(join(tmpdir(), "codebot-roster-ts-")), mkdtempSync(join(tmpdir(), "codebot-roster-rust-"))];
    setAgentRosterBackendFactory(null);
    plain = new CodeBotDatabase(dirs[0] ?? "");
    await Effect.runPromise(plain.initialize());
    helper = createSyncRustDb({ binary, env: { CODEBOT_USER_DATA: dirs[1] ?? "", CODEBOT_RUST_DB_ROSTER: "1" } });
    helper.call("db:init", { userData: dirs[1], appVersion: "test" });
    setAgentRosterBackendFactory(() => new RustAgentRoster(helper));
    routed = new CodeBotDatabase(dirs[1] ?? "");
    setAgentRosterBackendFactory(null);
    await Effect.runPromise(routed.initialize());
  });

  afterAll(() => {
    plain?.close();
    routed?.close();
    helper?.close();
    for (const dir of dirs) rmSync(dir, { recursive: true, force: true });
  });

  it("gives the same lists, roster events and projection rows as the TypeScript roster", () => {
    const both = (run: (database: CodeBotDatabase) => unknown) => [run(plain), run(routed)];
    const a = agent("a", "Alpha");
    const b = agent("b", "Beta", { effort: "high" });
    both((d) => d.replaceAgents("r:1", [a, b], "agents.synced"));
    both((d) =>
      d.replaceAgents("r:2", [agent("b", "Beta 2", { updatedAt: "2026-04-02T08:00:00.000Z" }), a], "agents.synced"),
    );
    const [fromTs, fromRust] = both((d) => d.listAgents());
    expect(fromRust).toEqual(fromTs);
    expect((fromRust as { id: string }[]).map((x) => x.id)).toEqual(["b", "a"]);
    const [latestTs, latestRust] = both((d) => d.latestRosterAgents());
    expect(latestRust).toEqual(latestTs);
    const [unclaimedTs, unclaimedRust] = both((d) => d.unclaimedThreads());
    expect(unclaimedRust).toEqual(unclaimedTs);
    expect(rows(routed)).toEqual(rows(plain));
  });

  it("hardDeleteAgent and the model-change event match", () => {
    const change = {
      initiatingAgentId: "a",
      targetAgentId: "b",
      previous: { provider: "codex", model: "gpt-5", reasoningEffort: "low" },
      next: { provider: "codex", model: "gpt-5.5", reasoningEffort: "high" },
    };
    for (const database of [plain, routed]) {
      database.replaceAgents(
        "r:3",
        [agent("b", "Beta 2", { model: "gpt-5.5" }), agent("a", "Alpha")],
        "agent.model-changed",
        change as never,
      );
      database.hardDeleteAgent("r:4", "a", "thread-a", [agent("b", "Beta 2", { model: "gpt-5.5" })]);
    }
    expect(routed.listAgents()).toEqual(plain.listAgents());
    expect(rows(routed)).toEqual(rows(plain));
    expect(routed.listAgents().map((x) => x.id)).toEqual(["b"]);
  });

  it("the TS roster reads what Rust wrote (shared file)", () => {
    expect(routed.connection.prepare("SELECT COUNT(*) AS n FROM projection_agents").get()).toEqual({ n: 1 });
  });
});
