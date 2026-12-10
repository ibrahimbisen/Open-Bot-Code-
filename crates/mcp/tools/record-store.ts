// biome-ignore-all lint: fixture recorder script, run by hand; it feeds loose JSON to the code under test.
// Records tests/fixtures/mcp-store.json (in crates/agent-host): what `McpServerStore` (`src/backend/mcp-server-store.ts`)
// gives on a REAL CodeBotDatabase in a temporary folder: each step's result or error (name and message), the warnings
// it logs, and the rows of `projection_mcp_servers` after it. Server ids come from a counter (`crypto.randomUUID` is
// replaced), so the Rust replay (`crates/agent-host/tests/mcp_store.rs`) gives the same ids.
//
// Run from the repo root (Node 24, as Electron main):
//   . $OBC/tools/env.sh; $OBC/tools/heavy.sh node_modules/.bin/tsx crates/mcp/tools/record-store.ts
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

let uuids = 0;
Object.defineProperty(globalThis.crypto, "randomUUID", {
  value: () => `00000000-0000-4000-8000-${String(++uuids).padStart(12, "0")}`,
  configurable: true,
});

const { CodeBotDatabase } = await import("../../../src/backend/codebot-database");
const { McpServerStore } = await import("../../../src/backend/mcp-server-store");
const { Effect } = await import("effect");

const out = join(dirname(fileURLToPath(import.meta.url)), "..", "..", "agent-host", "tests", "fixtures");
mkdirSync(out, { recursive: true });

const root = mkdtempSync(join(tmpdir(), "codebot-mcp-store-"));
const db = new CodeBotDatabase(root);
await Effect.runPromise(db.initialize());
const warnings: unknown[] = [];
const store = new McpServerStore(db, { warn: (message: string, data: unknown) => warnings.push({ message, data }) });

const NOW = "2026-12-10T10:00:00.000Z";
const LATER = "2026-12-10T11:00:00.000Z";

const stdio = (name: string, extra: Record<string, unknown> = {}) => ({
  id: "",
  name,
  transport: "stdio",
  enabled: true,
  command: "  npx  ",
  args: ["-y", " ", "server@1"],
  env: [
    { key: " API_KEY ", value: "secret-value-1" },
    { key: "", value: "dropped" },
  ],
  envPassthrough: [" HOME ", ""],
  workingDirectory: " /tmp/work ",
  url: "https://ignored.example",
  headers: [{ key: "X", value: "y" }],
  ...extra,
});
const http = (name: string, extra: Record<string, unknown> = {}) => ({
  id: "",
  name,
  transport: "http",
  enabled: false,
  command: "ignored",
  args: ["x"],
  env: [{ key: "A", value: "b" }],
  envPassthrough: ["X"],
  workingDirectory: "/x",
  url: " https://mcp.example.com/mcp ",
  headers: [
    { key: " Authorization ", value: "Bearer token-1234" },
    { key: " ", value: "dropped" },
  ],
  ...extra,
});

function rows() {
  return db.connection.prepare("SELECT * FROM projection_mcp_servers ORDER BY position, mcp_server_id").all();
}

function insertRow(row: Record<string, unknown>) {
  const full = {
    mcp_server_id: "raw",
    name: "raw",
    transport: "stdio",
    enabled: 1,
    command: "cmd",
    args_json: "[]",
    env_json: "[]",
    env_passthrough_json: "[]",
    working_directory: "",
    url: "",
    headers_json: "[]",
    position: 50,
    created_at: NOW,
    updated_at: NOW,
    ...row,
  };
  const keys = Object.keys(full);
  db.connection
    .prepare(`INSERT INTO projection_mcp_servers (${keys.join(", ")}) VALUES (${keys.map(() => "?").join(", ")})`)
    .run(...keys.map((key) => (full as Record<string, unknown>)[key] as never));
}

const steps: Array<{ op: string; args: unknown[] }> = [
  { op: "list", args: [] },
  { op: "save", args: [stdio("files"), NOW] },
  { op: "save", args: [http("remote"), NOW] },
  { op: "list", args: [] },
  { op: "listEnabled", args: [] },
  { op: "get", args: ["mcp-00000000-0000-4000-8000-000000000001"] },
  { op: "get", args: ["missing"] },
  { op: "save", args: [stdio(" files "), NOW] },
  { op: "save", args: [stdio("codebot"), NOW] },
  { op: "save", args: [stdio("Computer_Use"), NOW] },
  { op: "save", args: [stdio(""), NOW] },
  { op: "save", args: [stdio("x".repeat(81)), NOW] },
  { op: "save", args: [stdio("nocmd", { command: "  " }), NOW] },
  { op: "save", args: [http("badurl", { url: "ftp://x" }), NOW] },
  { op: "save", args: [http("badheader", { headers: [{ key: "Bad Header", value: "v" }] }), NOW] },
  { op: "save", args: [stdio("gone", { id: "mcp-unknown" }), NOW] },
  { op: "save", args: [stdio("files2", { id: "mcp-00000000-0000-4000-8000-000000000001" }), LATER] },
  { op: "save", args: [stdio("remote", { id: "mcp-00000000-0000-4000-8000-000000000001" }), LATER] },
  { op: "setEnabled", args: ["mcp-00000000-0000-4000-8000-000000000002", true, LATER] },
  { op: "setEnabled", args: ["mcp-00000000-0000-4000-8000-000000000002", false, LATER] },
  { op: "setEnabled", args: ["nope", true, LATER] },
  {
    op: "insertRow",
    args: [{ mcp_server_id: "bad-json", name: "badjson", args_json: "{}", env_json: '[{"key":1}]', position: 10 }],
  },
  {
    op: "insertRow",
    args: [
      {
        mcp_server_id: "many-args",
        name: "manyargs",
        args_json: JSON.stringify(Array.from({ length: 65 }, (_, i) => `a${i}`)),
        env_passthrough_json: '["ok", 3]',
        position: 11,
      },
    ],
  },
  { op: "insertRow", args: [{ mcp_server_id: "long-name", name: "n".repeat(81), position: 12 }] },
  {
    op: "insertRow",
    args: [
      {
        mcp_server_id: "secret-env",
        name: "secretenv",
        env_json: '[{"key":"MY_TOKEN","value":"tok-abcdef"}]',
        transport: "http",
        url: "https://x.example/?key=querysecret",
        headers_json: '[{"key":"Authorization","value":"Bearer hdr-secret"}]',
        position: 13,
      },
    ],
  },
  {
    op: "insertRow",
    args: [
      { mcp_server_id: "long-cmd", name: "longcmd", command: "c".repeat(4097), headers_json: '{"a":1}', position: 14 },
    ],
  },
  { op: "insertRow", args: [{ mcp_server_id: "zero", name: "zero", enabled: 0, position: 15 }] },
  { op: "list", args: [] },
  { op: "list", args: [] },
  { op: "setEnabled", args: ["bad-json", true, LATER] },
  { op: "setEnabled", args: ["long-cmd", true, LATER] },
  { op: "setEnabled", args: ["many-args", true, LATER] },
  { op: "setEnabled", args: ["zero", true, LATER] },
  { op: "list", args: [] },
  {
    op: "insertRow",
    args: [
      {
        mcp_server_id: "pin",
        name: "apple-apps",
        command: "npx",
        args_json: '["-y","mcp-icloud@2.1.3"]',
        position: 20,
      },
    ],
  },
  {
    op: "insertRow",
    args: [
      {
        mcp_server_id: "bridge",
        name: "linear",
        command: "npx",
        args_json: '["-y","mcp-remote@latest","https://mcp.linear.app/sse"]',
        position: 21,
      },
    ],
  },
  {
    op: "insertRow",
    args: [
      {
        mcp_server_id: "other",
        name: "notion",
        command: "npx",
        args_json: '["-y","mcp-remote@latest","https://other"]',
        position: 22,
      },
    ],
  },
  { op: "migrateCatalogRows", args: [LATER] },
  { op: "migrateCatalogRows", args: [LATER] },
  { op: "remove", args: ["mcp-00000000-0000-4000-8000-000000000001"] },
  { op: "remove", args: ["never"] },
  { op: "list", args: [] },
];

const recorded: unknown[] = [];
for (const step of steps) {
  warnings.length = 0;
  let outcome: Record<string, unknown>;
  try {
    let result: unknown;
    switch (step.op) {
      case "list":
        result = store.list();
        break;
      case "listEnabled":
        result = store.listEnabled();
        break;
      case "get":
        result = store.get(step.args[0] as string);
        break;
      case "save":
        result = store.save(step.args[0] as never, step.args[1] as string);
        break;
      case "setEnabled":
        result = store.setEnabled(step.args[0] as string, step.args[1] as boolean, step.args[2] as string);
        break;
      case "remove":
        result = store.remove(step.args[0] as string) ?? null;
        break;
      case "migrateCatalogRows":
        result = store.migrateCatalogRows(step.args[0] as string);
        break;
      case "insertRow":
        insertRow(step.args[0] as Record<string, unknown>);
        result = null;
        break;
      default:
        throw new Error(`unknown op ${step.op}`);
    }
    outcome = { result: result === undefined ? null : result };
  } catch (error) {
    const failure = error as Error;
    outcome = { error: { class: failure.constructor.name, name: failure.name, message: failure.message } };
  }
  recorded.push({ ...step, ...outcome, warnings: [...warnings], rows: rows() });
}

// The limit: 100 servers.
const limitSteps: unknown[] = [];
{
  const limitRoot = mkdtempSync(join(tmpdir(), "codebot-mcp-store-limit-"));
  const limitDb = new CodeBotDatabase(limitRoot);
  await Effect.runPromise(limitDb.initialize());
  const limitStore = new McpServerStore(limitDb, { warn: () => {} });
  for (let index = 0; index < 101; index += 1) {
    try {
      limitStore.save({ ...stdio(`s${index}`), env: [] } as never, NOW);
    } catch (error) {
      limitSteps.push({ index, error: { name: (error as Error).name, message: (error as Error).message } });
    }
  }
  limitSteps.push({ count: limitStore.list().length });
  limitDb.close();
  rmSync(limitRoot, { recursive: true, force: true });
}

db.close();
rmSync(root, { recursive: true, force: true });
const target = join(out, "mcp-store.json");
writeFileSync(target, `${JSON.stringify({ steps: recorded, limit: limitSteps }, null, 1)}\n`);
process.stdout.write(`${recorded.length} steps -> ${target}\n`);
