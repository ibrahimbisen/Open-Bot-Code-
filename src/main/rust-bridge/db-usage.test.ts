// @vitest-environment node
// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: test data and replies are plain JSON.
// biome-ignore-all lint/plugin: generic JSON rows.
// CODEBOT_RUST_DB_USAGE on: `database.usage.*` goes through the real `codebot-main-db` helper on a temp folder while the
// TS connection stays open on the same file (the usage report still reads through it). The same calls on a pure-TS
// database give the same records, checkpoints and totals. Skipped when the helper is not built.
import { existsSync, mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { Effect } from "effect";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { CodeBotDatabase } from "../../backend/codebot-database";
import { setAgentUsageBackend, type UsageSample } from "../../backend/database/agent-usage";
import { createSyncRustDb, resolveMainDbBinary, type SyncRustDb } from "./db-sync";
import { RustAgentUsage } from "./db-usage";

const binary = resolveMainDbBinary();
const tk = (a: number | null, b: number | null, c: number | null, d: number | null) => ({
  uncachedInput: a,
  cachedInput: b,
  cacheCreation: c,
  output: d,
});

describe.skipIf(!existsSync(binary))("usage callers on the Rust database (CODEBOT_RUST_DB_USAGE)", () => {
  let dirs: string[] = [];
  let helper: SyncRustDb;
  let plain: CodeBotDatabase;
  let routed: CodeBotDatabase;

  beforeAll(async () => {
    dirs = [mkdtempSync(join(tmpdir(), "codebot-usage-ts-")), mkdtempSync(join(tmpdir(), "codebot-usage-rust-"))];
    plain = new CodeBotDatabase(dirs[0] ?? "");
    routed = new CodeBotDatabase(dirs[1] ?? "");
    await Effect.runPromise(plain.initialize());
    helper = createSyncRustDb({ binary, env: { CODEBOT_USER_DATA: dirs[1] ?? "", CODEBOT_RUST_DB_USAGE: "1" } });
    helper.call("db:init", { userData: dirs[1], appVersion: "test" });
    await Effect.runPromise(routed.initialize());
  });

  afterAll(() => {
    setAgentUsageBackend(null);
    plain?.close();
    routed?.close();
    helper?.close();
    for (const dir of dirs) rmSync(dir, { recursive: true, force: true });
  });

  it("records, totals and turn reads match the TypeScript implementation", () => {
    const base = { agentId: "u1", sessionId: "s1", provider: "claude", model: "claude-sonnet-5-5" };
    const samples: UsageSample[] = [
      { ...base, turnId: "baseline", counterId: "c1", tokens: tk(100, 50, 0, 20), baseline: true },
      {
        ...base,
        turnId: "t1",
        counterId: "c1",
        tokens: tk(150, 60, 0, 40),
        baseline: false,
        occurredAt: "2026-05-02T10:01:00.000Z",
      },
      {
        ...base,
        turnId: "t2",
        counterId: "c1",
        tokens: tk(200, null, 0, 50),
        baseline: false,
        occurredAt: "2026-05-02T10:02:00.000Z",
      },
      {
        ...base,
        provider: "grok",
        model: "grok-4",
        turnId: "t3",
        counterId: "c3",
        costCounterId: "c3:cost",
        tokens: tk(5, 0, 0, 5),
        baseline: false,
        previousTokens: tk(0, 0, 0, 0),
        reportedCost: 1,
        occurredAt: "2026-05-02T10:03:00.000Z",
      },
    ];
    const run = (database: CodeBotDatabase, useRust: boolean) => {
      setAgentUsageBackend(useRust ? new RustAgentUsage(helper) : null);
      for (const sample of samples) database.usage.record(sample);
      database.usage.startTurn("u1", "s1", "t9", "claude", "claude-sonnet-5-5");
      database.usage.reroute("u1", "s1", "t9", "other");
      const out = {
        model: database.usage.turnModel("u1", "s1", "t9"),
        turn: database.usage.readTurn("u1", "t1", "2026-05-01T00:00:00.000Z"),
        totals: [1, 2, 3].map((n) => database.usage.readTurnTotals("u1", `t${n}`, "2026-05-01T00:00:00.000Z")),
        started: typeof database.usage.collectionStartedAt(),
      };
      setAgentUsageBackend(null);
      return out;
    };
    const fromTs = run(plain, false);
    const fromRust = run(routed, true);
    expect(fromRust).toEqual(fromTs);
    const rows = (database: CodeBotDatabase) => ({
      records: database.connection
        .prepare(
          "SELECT agent_id, record_id, turn_id, occurred_at, tokens_json, estimated_cost_usd, rate_basis FROM agent_usage_records ORDER BY record_id",
        )
        .all(),
      checkpoints: database.connection.prepare("SELECT * FROM agent_usage_checkpoints ORDER BY counter_id").all(),
    });
    expect(rows(routed)).toEqual(rows(plain));
    expect(rows(routed).records.length).toBe(3);
  });

  it("the TS usage report reads the rows Rust wrote", () => {
    setAgentUsageBackend(null);
    const report = routed.usage.readHost({ startDate: "2026-05-01", endDate: "2026-05-03", timeZone: "UTC" } as never);
    const reference = plain.usage.readHost({
      startDate: "2026-05-01",
      endDate: "2026-05-03",
      timeZone: "UTC",
    } as never);
    expect(report.totals).toEqual({ ...reference.totals });
    expect(report.totals.processedTokens).toBeGreaterThan(0);
  });
});
