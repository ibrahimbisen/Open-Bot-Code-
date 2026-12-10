// biome-ignore-all lint: fixture recorder script, run by hand; it feeds loose JSON to the code under test.
// Records tests/fixtures/analytics.json: the usage report of the Electron app (RT-WIRE3-B, `analytics.rs`).
//
// Each scenario runs on a temporary folder with the REAL CodeBotDatabase. The scenario's rows go into the usage tables
// (`agent_usage_records`, `agent_usage_activity`, `agent_usage_skill_loads`) as SQL, then each call runs the REAL
// `readUsageReport(connection, input)` (`host:get-analytics`, `AgentUsage.readHost`) or `AgentUsage.read(input)`
// (`agent:get-analytics`), and the file keeps its result or its error message. `collectionStartedAt` (the time the
// analytics migration ran) is written as <started> by both sides.
// Run from the repo root:  $OBC/tools/heavy.sh node_modules/.bin/tsx crates/agent-host/tools/record-analytics.ts
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const root = join(here, "..", "..", "..");
const out = join(here, "..", "tests", "fixtures");
mkdirSync(out, { recursive: true });

const { Effect } = await import("effect");
const { CodeBotDatabase } = await import(join(root, "src/backend/codebot-database.ts"));
const { readUsageReport } = await import(join(root, "src/backend/database/usage-report.ts"));

const sql = (value: string | number | null) =>
  value === null ? "NULL" : typeof value === "number" ? String(value) : `'${value.replace(/'/g, "''")}'`;

let serial = 0;
const record = (
  agent: string,
  provider: string,
  model: string,
  occurred: string,
  tokens: Record<string, number | null>,
  extra: { session?: string; turn?: string; cost?: number | null; recorded?: string } = {},
) => {
  serial += 1;
  return `INSERT INTO agent_usage_records VALUES (${[
    agent,
    `r${serial}`,
    extra.session ?? "s1",
    extra.turn ?? `t${serial}`,
    provider,
    model,
    occurred,
    JSON.stringify(tokens),
    extra.cost ?? null,
    null,
    extra.recorded ?? occurred,
  ]
    .map(sql)
    .join(", ")});`;
};
const activity = (
  agent: string,
  provider: string,
  kind: "turn" | "user" | "assistant",
  occurred: string,
  extra: { session?: string; turn?: string; model?: string } = {},
) => {
  serial += 1;
  return `INSERT INTO agent_usage_activity VALUES (${[
    agent,
    `a${serial}`,
    extra.session ?? "s1",
    extra.turn ?? "",
    provider,
    extra.model ?? "m",
    kind,
    occurred,
  ]
    .map(sql)
    .join(", ")});`;
};
const skillLoad = (
  agent: string,
  skill: string,
  occurred: string,
  tokens: number | null,
  extra: { provider?: string; model?: string; cost?: number | null } = {},
) => {
  serial += 1;
  return `INSERT INTO agent_usage_skill_loads VALUES (${[
    agent,
    `l${serial}`,
    "s1",
    "t1",
    extra.provider ?? "claude",
    extra.model ?? "claude-opus-5-5",
    skill,
    tokens,
    extra.cost ?? null,
    occurred,
  ]
    .map(sql)
    .join(", ")});`;
};

const full = (uncachedInput: number, cachedInput: number, cacheCreation: number, output: number) => ({
  uncachedInput,
  cachedInput,
  cacheCreation,
  output,
});

const range = (startDate: string, endDate: string, timeZone: string, agentId?: string) => ({
  startDate,
  endDate,
  timeZone,
  ...(agentId === undefined ? {} : { agentId }),
});

interface Call {
  kind: "host" | "agent";
  input: unknown;
}
interface Scenario {
  name: string;
  rows: string[];
  calls: Call[];
}

const mixedRows = (): string[] => [
  // Two agents, three providers, priced and unpriced models, a stored cost, incomplete and empty token counts.
  record("a1", "codex", "gpt-6.2-sol", "2026-11-16T10:00:00.000Z", full(1000, 200, 0, 300), { turn: "t1" }),
  record("a1", "codex", "gpt-6.2-sol", "2026-11-17T10:00:00.000Z", full(1000, 200, 0, 300), { turn: "t2" }),
  record("a1", "claude", "claude-opus-5-5", "2026-11-17T23:30:00.000Z", full(50, 5000, 100, 70), {
    turn: "t3",
    session: "s2",
  }),
  record("a2", "opencode", "mystery", "2026-11-18T01:00:00.000Z", full(10, 0, 0, 5), { cost: 0.125, turn: "t4" }),
  record("a2", "opencode", "mystery", "2026-11-18T02:00:00.000Z", full(10, 0, 0, 5), { turn: "t5" }),
  record(
    "a2",
    "codex",
    "gpt-6.2-sol",
    "2026-11-18T03:00:00.000Z",
    { uncachedInput: 40, cachedInput: null, cacheCreation: 0, output: 9 },
    { turn: "t6", recorded: "2026-11-19T00:00:00.000Z" },
  ),
  record(
    "a2",
    "codex",
    "gpt-6.2-sol",
    "2026-11-18T04:00:00.000Z",
    { uncachedInput: null, cachedInput: null, cacheCreation: null, output: null },
    { turn: "t7" },
  ),
  record("codebot:workflows", "claude", "claude-opus-5-5", "2026-11-18T05:00:00.000Z", full(7, 0, 0, 3), {
    turn: "w1",
    session: "w",
  }),
  // Outside every range below.
  record("a1", "codex", "gpt-6.2-sol", "2026-10-01T10:00:00.000Z", full(1, 1, 1, 1)),
  // Activity: turns (one without usage), user and assistant messages.
  activity("a1", "codex", "turn", "2026-11-16T10:00:00.000Z", { turn: "t1" }),
  activity("a1", "codex", "turn", "2026-11-17T10:00:00.000Z", { turn: "t2" }),
  activity("a1", "codex", "turn", "2026-11-17T11:00:00.000Z", { turn: "t-none" }),
  activity("a1", "codex", "user", "2026-11-17T09:59:00.000Z"),
  activity("a1", "codex", "assistant", "2026-11-17T10:01:00.000Z"),
  activity("a2", "opencode", "turn", "2026-11-18T01:00:00.000Z", { turn: "t4" }),
  activity("a2", "opencode", "user", "2026-11-18T00:59:00.000Z"),
  activity("a3", "grok", "assistant", "2026-11-18T06:00:00.000Z", { model: "grok-4.6" }),
  // Skill loads: priced, a stored cost, no token count, ties in the order.
  skillLoad("a1", "pdf", "2026-11-17T10:00:00.000Z", 1200),
  skillLoad("a2", "pdf", "2026-11-18T10:00:00.000Z", 300),
  skillLoad("a1", "docx", "2026-11-17T10:00:00.000Z", 1500, { cost: 0.5 }),
  skillLoad("a1", "xlsx", "2026-11-17T10:00:00.000Z", null),
  skillLoad("a2", "Alpha", "2026-11-17T12:00:00.000Z", 750),
  skillLoad("a2", "beta", "2026-11-17T12:00:00.000Z", 750),
  skillLoad("a2", "old", "2026-10-01T12:00:00.000Z", 10),
];

const scenarios: Scenario[] = [
  { name: "empty", rows: [], calls: [{ kind: "host", input: range("2026-11-16", "2026-11-18", "UTC") }] },
  {
    name: "mixed",
    rows: mixedRows(),
    calls: [
      { kind: "host", input: range("2026-11-16", "2026-11-18", "UTC") },
      { kind: "host", input: range("2026-11-16", "2026-11-18", "America/New_York") },
      { kind: "host", input: range("2026-11-17", "2026-11-18", "Asia/Kolkata") },
      { kind: "host", input: range("2026-11-17", "2026-11-17", "Pacific/Chatham") },
      { kind: "host", input: range("2026-11-16", "2026-11-18", "UTC", "a1") },
      { kind: "host", input: range("2026-11-16", "2026-11-18", "UTC", "codebot:workflows") },
      { kind: "host", input: range("2026-11-16", "2026-11-18", "UTC", "nobody") },
      { kind: "host", input: range("2026-11-18", "2026-11-18", "Etc/GMT+5") },
      { kind: "agent", input: range("2026-11-16", "2026-11-18", "UTC", "a1") },
      { kind: "agent", input: range("2026-11-16", "2026-11-19", "Europe/Berlin", "a2") },
      { kind: "agent", input: { ...range("2026-11-16", "2026-11-18", "UTC", "a2"), extra: true } },
    ],
  },
  {
    name: "a day that changes the clock",
    rows: [
      record("a1", "claude", "claude-opus-5-5", "2026-03-08T04:30:00.000Z", full(10, 0, 0, 1)),
      record("a1", "claude", "claude-opus-5-5", "2026-03-08T05:30:00.000Z", full(20, 0, 0, 2)),
      record("a1", "claude", "claude-opus-5-5", "2026-03-09T03:59:59.999Z", full(30, 0, 0, 3)),
      record("a1", "claude", "claude-opus-5-5", "2026-03-09T04:00:00.000Z", full(40, 0, 0, 4)),
    ],
    calls: [
      { kind: "host", input: range("2026-03-07", "2026-03-09", "America/New_York") },
      { kind: "host", input: range("2026-03-08", "2026-03-08", "america/new_york") },
    ],
  },
  {
    name: "bad inputs",
    rows: [],
    calls: [
      { kind: "host", input: null },
      { kind: "host", input: "x" },
      { kind: "host", input: { startDate: "2026-01-01", endDate: "2026-01-02" } },
      { kind: "host", input: range("2026-1-01", "2026-01-02", "UTC") },
      { kind: "host", input: range("2026-02-30", "2026-03-02", "UTC") },
      { kind: "host", input: range("2026-01-03", "2026-01-02", "UTC") },
      { kind: "host", input: range("2025-01-01", "2026-01-02", "UTC") },
      { kind: "host", input: range("2025-01-01", "2026-01-01", "UTC") },
      { kind: "host", input: range("2026-01-01", "2026-01-02", "Nowhere/City") },
      { kind: "host", input: range("2026-01-01", "2026-01-02", "") },
      { kind: "host", input: range("2026-01-01", "2026-01-02", "x".repeat(101)) },
      { kind: "host", input: { ...range("2026-01-01", "2026-01-02", "UTC"), agentId: "" } },
      { kind: "host", input: { ...range("2026-01-01", "2026-01-02", "UTC"), agentId: 5 } },
      { kind: "host", input: { ...range("2026-01-01", "2026-01-02", "UTC"), agentId: "a".repeat(257) } },
      { kind: "host", input: range("２０２６-01-01", "2026-01-02", "UTC") },
      { kind: "agent", input: range("2026-01-01", "2026-01-02", "UTC") },
      { kind: "agent", input: { ...range("2026-01-01", "2026-01-02", "UTC"), agentId: "" } },
      { kind: "agent", input: range("2026-01-01", "2026-01-02", "Nowhere/City", "a1") },
    ],
  },
];

const masked = (value: any) => {
  if (value && typeof value === "object" && "collectionStartedAt" in value)
    return { ...value, collectionStartedAt: "<started>" };
  return value;
};

const results = [];
for (const scenario of scenarios) {
  const folder = mkdtempSync(join(tmpdir(), "codebot-analytics-"));
  const userData = join(folder, "user-data");
  mkdirSync(userData, { recursive: true });
  const db = new CodeBotDatabase(userData);
  const initialized = db.initialize() as unknown;
  if (Effect.isEffect(initialized)) await Effect.runPromise(initialized as any);
  try {
    for (const statement of scenario.rows) db.connection.exec(statement);
    const calls = scenario.calls.map((call) => {
      try {
        const result =
          call.kind === "host" ? readUsageReport(db.connection, call.input as any) : db.usage.read(call.input as any);
        return { ...call, result: masked(JSON.parse(JSON.stringify(result))) };
      } catch (error) {
        return { ...call, error: error instanceof Error ? error.message : String(error) };
      }
    });
    results.push({ name: scenario.name, rows: scenario.rows, calls });
  } finally {
    db.close?.();
    rmSync(folder, { recursive: true, force: true });
  }
}
writeFileSync(join(out, "analytics.json"), `${JSON.stringify({ scenarios: results }, null, 2)}\n`);
console.log(`analytics.json: ${results.length} scenarios, ${results.reduce((n, s) => n + s.calls.length, 0)} calls`);
