// biome-ignore-all lint: recorder script, run by hand with bun; it feeds loose values to the code under test.
// Records the OpenCode usage readers (src/backend/opencode-usage.ts) into tests/fixtures/opencode-usage.cases.json
// for opencode_usage.rs: the Go usage read with a scripted `fetch` (no network), the saved key lookups in
// `auth.json` and `opencode.db` (temp folders), the provider key check and the refusal status.
// Run: bun crates/providers/tests/ts/record-opencode-usage.ts
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { DatabaseSync } from "node:sqlite";
import { Effect } from "effect";
import {
  hasOpenCodeProviderKey,
  readOpenCodeGoUsage,
  readOpenCodeRefusalStatus,
  readOpenCodeStoredKey,
} from "../../../../src/backend/opencode-usage";

type Reply = { status: number; body?: string } | { fail: string };
let replies: Record<string, Reply> = {};
let calls: string[] = [];
globalThis.fetch = (async (url: string, init: { headers: Record<string, string> }) => {
  const bearer = init.headers.Authorization.replace(/^Bearer /u, "");
  calls.push(bearer);
  if (url !== "https://opencode.ai/zen/go/v1/usage") throw new Error(`unexpected ${url}`);
  const reply = replies[bearer] ?? { status: 401 };
  if ("fail" in reply) throw new TypeError(reply.fail);
  return new Response(reply.body ?? "", { status: reply.status });
}) as typeof fetch;

const run = async <A>(effect: Effect.Effect<A, any>) => {
  const outcome = await Effect.runPromise(Effect.result(effect));
  return outcome._tag === "Success"
    ? { ok: outcome.success }
    : { error: String((outcome.failure as { cause?: { message?: string } }).cause?.message) };
};

const day = "2026-03-01T00:00:00.000Z";
const later = "2026-04-01T00:00:00.000Z";
const bodies: unknown[] = [
  { usage: { rolling: { percent: 12.5, resetsAt: day } } },
  { usage: { rolling: { percent: 150, resetsAt: null }, weekly: { percent: -3, resetsAt: day } } },
  { usage: { weekly: { percent: 40, resetsAt: day }, monthly: { percent: 60, resetsAt: later } } },
  { usage: { weekly: { percent: 70, resetsAt: day }, monthly: { percent: 60, resetsAt: later } } },
  { usage: { weekly: { percent: 100, resetsAt: later }, monthly: { percent: 100, resetsAt: day } } },
  { usage: { weekly: { percent: 100, resetsAt: day }, monthly: { percent: 100 } } },
  { usage: { monthly: { percent: 5, resetsAt: "not a date" } } },
  { usage: { rolling: { percent: "5" }, weekly: [], monthly: null } },
  { usage: { rolling: { percent: 1, resetsAt: 7 } } },
  { usage: [] },
  {},
  [],
  null,
];
const usage = [];
for (const body of bodies) {
  replies = { k: { status: 200, body: JSON.stringify(body) } };
  usage.push({ name: JSON.stringify(body), replies, result: await run(readOpenCodeGoUsage("k")) });
}
for (const [name, reply] of [
  ["unauthorized", { status: 401 }],
  ["forbidden", { status: 403, body: "nope" }],
  ["server error", { status: 500, body: "x" }],
  ["not found", { status: 404 }],
  ["bad json", { status: 200, body: "{oops" }],
  ["empty body", { status: 200, body: "" }],
  ["network", { fail: "fetch failed" }],
] as const) {
  replies = { k: reply };
  usage.push({ name, replies, result: await run(readOpenCodeGoUsage("k")) });
}

const root = mkdtempSync(join(tmpdir(), "opencode-usage-rec-"));
const makeDb = (folder: string, file = "opencode.db") => {
  const database = new DatabaseSync(join(folder, file));
  database.exec(`CREATE TABLE credential (id TEXT PRIMARY KEY, integration_id TEXT, value TEXT, active INTEGER, time_created INTEGER);
    CREATE TABLE session_message (session_id TEXT, seq INTEGER, data);`);
  return database;
};
interface Setup {
  name: string;
  auth?: string;
  env?: Record<string, string>;
  credentials?: [string, string, unknown, number | null, number][];
  messages?: [string, number, unknown][];
  dbFile?: string;
  noDb?: boolean;
}
const consoleKey = (key: string, server?: unknown) =>
  JSON.stringify({ type: "key", key, ...(server === undefined ? {} : { metadata: { server } }) });
const setups: Setup[] = [
  { name: "nothing", noDb: true },
  { name: "go key in auth", auth: JSON.stringify({ "opencode-go": { type: "api", key: " go1 " } }), noDb: true },
  { name: "env key", env: { OPENCODE_API_KEY: " envkey " }, noDb: true },
  {
    name: "auth go wins over env",
    auth: JSON.stringify({ "opencode-go": { type: "api", key: "go1" } }),
    env: { OPENCODE_API_KEY: "envkey" },
    noDb: true,
  },
  {
    name: "console in auth",
    auth: JSON.stringify({
      opencode: { type: "api", key: "c1", metadata: { server: "https://opencode.ai/console/" } },
      "opencode-go": { type: "oauth", key: "x" },
    }),
    noDb: true,
  },
  {
    name: "console in auth, other server",
    auth: JSON.stringify({ opencode: { type: "api", key: "c1", metadata: { server: "https://example.com/console" } } }),
    noDb: true,
  },
  {
    name: "console in auth, metadata not record",
    auth: JSON.stringify({ opencode: { type: "api", key: "c2", metadata: [1] } }),
    noDb: true,
  },
  {
    name: "console in auth, server path",
    auth: JSON.stringify({
      opencode: { type: "api", key: "c3", metadata: { server: "HTTPS://OpenCode.ai:443/console//?x=1" } },
    }),
    noDb: true,
  },
  { name: "auth not json", auth: "{", env: { OPENCODE_API_KEY: "e" }, noDb: true },
  { name: "auth array", auth: "[1]", noDb: true },
  {
    name: "inline auth",
    auth: JSON.stringify({ "opencode-go": { type: "api", key: "file" } }),
    env: { OPENCODE_AUTH_CONTENT: JSON.stringify({ "opencode-go": { type: "api", key: "inline" } }) },
    credentials: [["1", "opencode", consoleKey("dbkey"), 1, 5]],
  },
  {
    name: "db console key",
    credentials: [
      ["1", "opencode", consoleKey("old"), 1, 1],
      ["2", "opencode", consoleKey(" newer "), 1, 9],
      ["3", "opencode", consoleKey("inactive"), 0, 99],
      ["4", "opencode-go", consoleKey("go-db"), 1, 1],
    ],
    auth: JSON.stringify({ "opencode-go": { type: "api", key: "go1" }, opencode: { type: "api", key: "newer" } }),
  },
  {
    name: "db console key other server",
    credentials: [["1", "opencode", consoleKey("srv", "https://elsewhere.dev"), 1, 1]],
  },
  {
    name: "db active ordering",
    credentials: [
      ["a", "opencode", consoleKey("one"), 1, 9],
      ["b", "opencode", consoleKey("two"), 2, 1],
      ["c", "opencode", consoleKey("three"), null, 50],
    ],
  },
  {
    name: "db bad values",
    credentials: [
      ["a", "opencode", "{not json", 1, 9],
      ["b", "opencode-go", JSON.stringify({ type: "api", key: "x" }), 1, 1],
      ["c", "anthropic", JSON.stringify({ type: "oauth" }), 1, 1],
    ],
  },
  {
    name: "db metadata null",
    credentials: [["a", "opencode", JSON.stringify({ type: "key", key: "mn", metadata: null }), 1, 1]],
  },
  {
    name: "db metadata array",
    credentials: [["a", "opencode", JSON.stringify({ type: "key", key: "ma", metadata: [] }), 1, 1]],
  },
  { name: "db blank key", credentials: [["a", "opencode", consoleKey("  "), 1, 1]] },
  {
    name: "db custom file",
    dbFile: "other.db",
    env: { OPENCODE_DB: "other.db" },
    credentials: [["a", "opencode", consoleKey("custom"), 1, 1]],
  },
  { name: "db memory", env: { OPENCODE_DB: ":memory:" }, credentials: [["a", "opencode", consoleKey("mem"), 1, 1]] },
  {
    name: "provider keys in auth",
    auth: JSON.stringify({ anthropic: { type: "oauth" }, openai: { key: 1 }, google: "x", "": { type: "" } }),
    credentials: [
      ["a", "openrouter", "{}", 1, 1],
      ["b", "mistral", "{}", 0, 1],
    ],
  },
  {
    name: "messages",
    credentials: [],
    messages: [
      ["s1", 1, JSON.stringify({ error: { type: "provider.auth", status: 401 } })],
      ["s1", 2, JSON.stringify({ error: { type: "provider.auth", status: 403.5 } })],
      ["s2", 5, JSON.stringify({ error: { type: "provider.auth", status: 401 } })],
      ["s2", 6, JSON.stringify({ error: { type: "other", status: 401 } })],
      ["s3", 1, JSON.stringify({ error: { type: "provider.auth", status: "401" } })],
      ["s4", 1, 42],
      ["s5", 1, "nope"],
    ],
  },
];

const keys = [];
const providers = ["anthropic", "openai", "google", "", "openrouter", "mistral", "opencode", "constructor"];
const sessions = ["s1", "s2", "s3", "s4", "s5", "missing"];
const integrations = ["opencode", "opencode-go", "anthropic"];
for (const setup of setups) {
  const folder = mkdtempSync(join(root, "case-"));
  const data = join(folder, "opencode");
  mkdirSync(data, { recursive: true });
  if (setup.auth !== undefined) writeFileSync(join(data, "auth.json"), setup.auth);
  if (!setup.noDb) {
    const database = makeDb(data, setup.dbFile);
    for (const row of setup.credentials ?? [])
      database
        .prepare("INSERT INTO credential VALUES (?, ?, ?, ?, ?)")
        .run(...(row as [string, string, string, number, number]));
    for (const row of setup.messages ?? [])
      database.prepare("INSERT INTO session_message VALUES (?, ?, ?)").run(...(row as [string, number, string]));
    database.close();
  }
  const env = { XDG_DATA_HOME: folder, ...setup.env };
  const saved = { ...process.env };
  for (const name of ["OPENCODE_API_KEY", "OPENCODE_AUTH_CONTENT", "OPENCODE_DB"]) delete process.env[name];
  Object.assign(process.env, env);
  calls = [];
  replies = {};
  const usageResult = await run(readOpenCodeGoUsage(null));
  const tried = calls;
  process.env = saved;
  const has = Object.fromEntries(
    await Promise.all(providers.map(async (p) => [p, (await run(hasOpenCodeProviderKey(p, env))).ok])),
  );
  const refusals = Object.fromEntries(
    await Promise.all(sessions.map(async (s) => [s, (await run(readOpenCodeRefusalStatus(s, env))).ok])),
  );
  const stored = Object.fromEntries(
    await Promise.all(integrations.map(async (i) => [i, (await run(readOpenCodeStoredKey(i, env))).ok])),
  );
  keys.push({ ...setup, folderRelative: true, env, tried, usage: usageResult, has, refusals, stored });
}
rmSync(root, { recursive: true, force: true });

const out = new URL("../fixtures/opencode-usage.cases.json", import.meta.url);
await Bun.write(out, `${JSON.stringify({ usage, keys }, null, 2)}\n`);
console.log("wrote", out.pathname, usage.length, keys.length);
