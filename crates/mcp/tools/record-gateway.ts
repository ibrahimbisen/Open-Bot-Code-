// biome-ignore-all lint: fixture recorder script, run by hand; it feeds loose JSON to the code under test.
// Records tests/fixtures/mcp-gateway.json (in crates/agent-host): what the REAL `McpGateway`
// (`src/backend/agent/mcp-gateway.ts`) does without sign-ins (no `mcpOAuth`), on a real `CodeBotDatabase` in a
// temporary folder and the local stdio mock of `mock-mcp-server.mjs`: each step's result or error, and the hook calls
// it made (runtime refreshes with their timing, emitted errors, warnings). Ids come from a counter, as in
// `record-store.ts`. The mock's path is written as `MOCK`.
//
// Run from the repo root (Node 24, as Electron main):
//   . $OBC/tools/env.sh; $OBC/tools/heavy.sh node_modules/.bin/tsx crates/mcp/tools/record-gateway.ts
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
const { McpGateway } = await import("../../../src/backend/agent/mcp-gateway");
const { Effect } = await import("effect");

const here = dirname(fileURLToPath(import.meta.url));
const mock = join(here, "mock-mcp-server.mjs");
const out = join(here, "..", "..", "agent-host", "tests", "fixtures");
mkdirSync(out, { recursive: true });

const root = mkdtempSync(join(tmpdir(), "codebot-mcp-gateway-"));
const db = new CodeBotDatabase(root);
await Effect.runPromise(db.initialize());
const events: unknown[] = [];
const servers = new McpServerStore(db, {
  warn: (message: string, data: unknown) => events.push({ storeWarn: message, data }),
});
const logger: any = {
  warn: (message: string, data: unknown) => events.push({ warn: message, data }),
  info: () => {},
  error: () => {},
  debug: () => {},
};
const gateway = new McpGateway({
  servers,
  credentials: {} as any,
  computerUseMcpServer: () => null,
  logger,
  hooks: {
    emitError: (code: string, error: unknown) => events.push({ emitError: code, text: String(error) }),
    refreshAllAgentRuntimes: (timing: string) => Effect.sync(() => void events.push({ refresh: timing })),
  },
});

const program = (name: string, extra: Record<string, unknown> = {}) => ({
  id: "",
  name,
  transport: "stdio",
  enabled: true,
  command: "node",
  args: [mock, "stdio", "ok"],
  env: [{ key: "API_TOKEN", value: "secret-env-value" }],
  envPassthrough: [],
  workingDirectory: "",
  url: "",
  headers: [],
  ...extra,
});
const site = (name: string, extra: Record<string, unknown> = {}) => ({
  id: "",
  name,
  transport: "http",
  enabled: true,
  command: "",
  args: [],
  env: [],
  envPassthrough: [],
  workingDirectory: "",
  url: "https://mcp.example.com/x",
  headers: [{ key: "Authorization", value: "Bearer secret-header-value" }],
  ...extra,
});

const recorded = (value: unknown): unknown =>
  value === undefined ? null : JSON.parse(JSON.stringify(value).replaceAll(mock, "MOCK"));

const steps: unknown[] = [];
async function step(op: string, args: unknown[], run: () => unknown): Promise<any> {
  events.length = 0;
  let result: unknown;
  let error: unknown;
  try {
    const value = run();
    result = Effect.isEffect(value) ? await Effect.runPromise(value as any) : await value;
  } catch (failure: any) {
    const inner = failure?.cause && failure?._tag ? failure.cause : failure;
    error = { name: inner?.name, message: inner?.message };
  }
  steps.push({
    op,
    args: recorded(args),
    ...(error === undefined ? { result: recorded(result) } : { error }),
    events: recorded([...events]),
  });
  return result;
}

const id = (list: any, name: string) => list.find((row: any) => row.name === name)?.id;

await step("list", [], () => gateway.list());
let list = await step("save", [program("files")], () => gateway.save({ config: program("files") }));
const files = id(list, "files");
list = await step("save", [program("files2", { id: files })], () =>
  gateway.save({ config: program("files2", { id: files }) }),
);
await step("setEnabled", [files, false], () => gateway.setEnabled({ mcpServerId: files, enabled: false }));
await step("setEnabled", [files, true], () => gateway.setEnabled({ mcpServerId: files, enabled: true }));
list = await step("save", [site("site")], () => gateway.save({ config: site("site") }));
const web = id(list, "site");
await step("signIns", [], () => gateway.signIns());
await step("signInApp", [web], () => gateway.signInApp({ mcpServerId: web }));
await step("saveSignInApp", [files, "client"], () =>
  gateway.saveSignInApp({ mcpServerId: files, clientId: "client", clientSecret: "", scope: "" } as any),
);
await step("saveSignInApp", [web, ""], () =>
  gateway.saveSignInApp({ mcpServerId: web, clientId: "", clientSecret: "", scope: "" } as any),
);
await step("removeSignInApp", [web], () => gateway.removeSignInApp({ mcpServerId: web }));
await step("signOut", [web], () => gateway.signOut({ mcpServerId: web }));
await step("receiveSignInAddress", [web], () => gateway.receiveSignInAddress("https://mcp.example.com/x", "x"));
await step("signInLink", [], () => gateway.signInLink("https://mcp.example.com/x"));
await step("signInFailure", [], () => gateway.signInFailure("https://mcp.example.com/x"));
await step("signInOffer", [gateway.list().find((row) => row.id === web)], () =>
  gateway.signInOffer(gateway.list().find((row) => row.id === web)!),
);
await step("enabled", [], () => gateway.enabled());
await step("builtIn", [], () => gateway.builtIn());
await step("handoffNames", [], () => gateway.handoffLog().names());
const saved = () => gateway.list().find((row) => row.id === files)!;
await step("test", [saved()], () => gateway.test({ config: saved() }));
await step("test", [saved()], () => gateway.test({ config: saved() }));
await step("recordFailedStart", [saved()], () => gateway.recordFailedStart(saved()));
await step("test", [saved()], () => gateway.test({ config: saved() }));
await step("test", [saved()], () => gateway.test({ config: saved() }));
await step("test", [program("unsaved")], () => gateway.test({ config: program("unsaved") }));
await step("test", [program("  ")], () => gateway.test({ config: program("  ") }));
const badHeader = site("h", { url: "http://127.0.0.1:1/mcp", headers: [{ key: "bad key", value: "v" }] });
await step("test", [badHeader], () =>
  gateway.test({ config: site("h", { url: "http://127.0.0.1:1/mcp", headers: [{ key: "bad key", value: "v" }] }) }),
);
await step("inspect", [badHeader, false], () =>
  gateway.inspect(site("h", { url: "http://127.0.0.1:1/mcp", headers: [{ key: "bad key", value: "v" }] }) as any),
);
await step("inspect", [site("h", { url: "nope" }), false], () => gateway.inspect(site("h", { url: "nope" }) as any));
await step("inspect", [saved(), true], () => gateway.inspect(saved(), true));
await step("callTool", [saved(), "alpha", { x: 1 }], () => gateway.callTool(saved(), "alpha", { x: 1 }));
await step("callTool", [saved(), "fail", {}], () => gateway.callTool(saved(), "fail", {}));
const drops = [
  { name: "files2", reason: "command_not_found", detail: "Command not found: /opt/tools/bin/files" },
  { name: "other", reason: "command_not_found", detail: "Command not found: files" },
  { name: "files2", reason: "unusable", detail: "The server is off. secret-env-value" },
  { name: "files2", reason: "failed_in_provider", detail: "The provider could not start it." },
  { name: "ghost", reason: "unusable", detail: "Sign in to ghost.", signIn: true },
];
await step("reportDrops", ["claude", drops], () => gateway.reportDrops("claude" as any, drops as any));
await step("reportDrops", ["claude", drops], () => gateway.reportDrops("claude" as any, drops as any));
await step("reportDrops", ["codex", drops], () => gateway.reportDrops("codex" as any, drops as any));
await step("changed", ["now", ["other"]], () => gateway.changed("now", ["other"]));
await step("reportDrops", ["claude", drops], () => gateway.reportDrops("claude" as any, drops as any));
const secretText = "env secret-env-value and header secret-header-value and sk-ant-api03-abcdefghijklmnopqrstuvwxyz";
await step("redact", [secretText], () => gateway.redact(secretText));
await step("redactForAgent", [secretText], () => gateway.redactForAgent(secretText));
await step("remove", [web], () => gateway.remove({ mcpServerId: web }));
await step("remove", [files], () => gateway.remove({ mcpServerId: files }));
await step("remove", ["missing"], () => gateway.remove({ mcpServerId: "missing" }));
await step("list", [], () => gateway.list());

writeFileSync(join(out, "mcp-gateway.json"), `${JSON.stringify({ steps }, null, 2)}\n`);
console.log(`${steps.length} steps -> ${join(out, "mcp-gateway.json")}`);
rmSync(root, { recursive: true, force: true });
process.exit(0);
