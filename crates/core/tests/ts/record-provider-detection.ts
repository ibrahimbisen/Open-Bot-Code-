// biome-ignore-all lint: recorder script, run by hand with bun; it feeds loose values to the code under test.
// Records the TS behavior of `providerDetection` scan-model-servers, scan-agents and discover-models for the Rust
// parity tests of `crates/core/src/channels/provider_detection/scan.rs` (CLIENT-B): `parseDiscoverModels`,
// `scanAcpAgents` (with a made-up command lookup) and `ProviderDiscovery` (real `probeModels` and
// `recognizeServerKind`, TypeScript path) against a local raw HTTP mock. Every request to another address is refused
// (the usual local ports are never read), and the Rust test does the same.
// Run from the repo root, with CODEBOT_RUST_SERVICES unset:
//   $OBC/tools/heavy.sh bun crates/core/tests/ts/record-provider-detection.ts
import { mkdirSync, mkdtempSync, rmSync, utimesSync, writeFileSync } from "node:fs";
import { createServer, type Socket } from "node:net";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { Effect } from "effect";
import { scanAcpAgents } from "../../../../src/backend/acp-agent-scan";
import { parseDiscoverModels } from "../../../../src/main/ipc/provider-detection-inputs";
import { ModelReleaseCatalog } from "../../../../src/main/model-visibility";
import { createProviderDetection } from "../../../../src/main/provider-detection";

if (process.env.CODEBOT_RUST_SERVICES)
  throw new Error("Unset CODEBOT_RUST_SERVICES: the TypeScript reader is the oracle.");

function outcome(run: () => unknown): unknown {
  try {
    return { ok: run() ?? null };
  } catch (error) {
    return { error: (error as Error).message };
  }
}

async function settle(run: () => Promise<unknown>): Promise<unknown> {
  try {
    return { ok: (await run()) ?? null };
  } catch (error) {
    return { error: (error as Error).message };
  }
}

// ---- the mock ------------------------------------------------------------------------------------------------

interface Answer {
  status?: number;
  headers?: [string, string][];
  body?: string;
}
let routes: Record<string, Answer> = {};
let requests: string[] = [];
const sockets = new Set<Socket>();
const server = createServer((socket) => {
  sockets.add(socket);
  socket.on("close", () => sockets.delete(socket));
  socket.on("error", () => {});
  let received = Buffer.alloc(0);
  socket.on("data", (chunk) => {
    received = Buffer.concat([received, chunk]);
    const end = received.indexOf("\r\n\r\n");
    if (end < 0) return;
    const head = received.subarray(0, end).toString("latin1").split("\r\n");
    received = Buffer.alloc(0);
    const [method, path] = (head[0] ?? "").split(" ");
    const headers: Record<string, string> = {};
    for (const line of head.slice(1)) {
      const colon = line.indexOf(":");
      headers[line.slice(0, colon).trim().toLowerCase()] = line.slice(colon + 1).trim();
    }
    const extra = Object.keys(headers)
      .filter((name) => name === "authorization" || name.startsWith("x-"))
      .sort()
      .map((name) => `${name}=${headers[name]}`);
    requests.push([`${method} ${path}`, `accept=${headers.accept ?? ""}`, ...extra].join(" "));
    const answer = routes[`${method} ${path}`] ?? { status: 404, body: "not found" };
    const body = Buffer.from(answer.body ?? "");
    const lines = [`HTTP/1.1 ${answer.status ?? 200} X`, `Content-Length: ${body.length}`, "Connection: close"];
    for (const [name, value] of answer.headers ?? [["Content-Type", "application/json"]])
      lines.push(`${name}: ${value}`);
    socket.end(Buffer.concat([Buffer.from(`${lines.join("\r\n")}\r\n\r\n`, "latin1"), body]));
  });
});
const ORIGIN: string = await new Promise((done) =>
  server.listen(0, "127.0.0.1", () => {
    const address = server.address();
    done(`http://127.0.0.1:${typeof address === "object" && address ? address.port : 0}`);
  }),
);
const HOST = ORIGIN.slice("http://".length);
const PORT = HOST.slice(HOST.indexOf(":") + 1);

const realFetch = globalThis.fetch;
globalThis.fetch = (async (input: any, init?: any) => {
  const url = new URL(typeof input === "string" ? input : input instanceof URL ? input.href : input.url);
  if (url.origin !== ORIGIN) throw Object.assign(new TypeError("fetch failed"), { cause: { code: "ECONNREFUSED" } });
  return realFetch(input, init);
}) as typeof fetch;

function fill(value: unknown): any {
  if (typeof value === "string") return value.replaceAll("{origin}", ORIGIN).replaceAll("{host}", HOST);
  if (Array.isArray(value)) return value.map(fill);
  if (value && typeof value === "object")
    return Object.fromEntries(Object.entries(value).map(([k, v]) => [k, fill(v)]));
  return value;
}
function placeholders(value: unknown): any {
  if (typeof value === "string")
    return value.replaceAll(ORIGIN, "{origin}").replaceAll(HOST, "{host}").replaceAll(PORT, "{port}");
  if (Array.isArray(value)) return value.map(placeholders);
  if (value && typeof value === "object")
    return Object.fromEntries(Object.entries(value).map(([k, v]) => [k, placeholders(v)]));
  return value;
}

// ---- parseDiscoverModels -----------------------------------------------------------------------------------

const discoverInputs: unknown[] = [
  null,
  {},
  { baseUrl: "http://h/v1" },
  { baseUrl: "http://h/v1", apiKey: " k ", headers: [{ name: "X-A", value: "1" }], savedProviderId: "saved" },
  { baseUrl: "http://h/v1", headers: "x" },
  { baseUrl: "http://h/v1", headers: [{ name: "bad name", value: "1" }] },
  {
    baseUrl: "http://h/v1",
    headers: [
      { name: "X-A", value: "1" },
      { name: "x-a", value: "2" },
    ],
  },
  { baseUrl: "http://h/v1", headers: [{ name: "X-A", value: 3 }] },
  { baseUrl: "http://h/v1", headers: [{ name: "X-A", value: "" }] },
  { baseUrl: "http://h/v1", headers: [3] },
  { baseUrl: "http://h/v1", headers: Array.from({ length: 33 }, (_, i) => ({ name: `X-${i}`, value: "v" })) },
  { baseUrl: "http://h/v1", headers: [{ name: "x".repeat(129), value: "v" }] },
  { baseUrl: "http://h/v1", savedProviderId: "Bad" },
  { baseUrl: "ftp://h" },
];
const parsers = discoverInputs.map((input) => ({ input, ...(outcome(() => parseDiscoverModels(input)) as object) }));

// ---- scanAcpAgents -----------------------------------------------------------------------------------------

/** The made-up command lookup: `<name>` in a folder list (or `PATH` for null) -> the file. */
type Table = Record<string, string>;
const lookup = (table: Table) => (name: string, options: { searchPath?: readonly string[] }) =>
  Effect.succeed(table[`${name}@${options.searchPath ? options.searchPath.join(",") : "PATH"}`] ?? null);
const agentCases: { folders: string[]; taken: string[]; table: Table }[] = [
  { folders: [], taken: [], table: {} },
  { folders: [], taken: [], table: { "goose@PATH": "/usr/bin/goose", "qwen@PATH": "/usr/bin/qwen" } },
  {
    folders: ["/opt/bin", "~", "~/tools"],
    taken: ["goose"],
    table: { "goose@/opt/bin,/home/me,/home/me/tools": "/opt/bin/goose", "omp@PATH": "/usr/bin/omp" },
  },
  { folders: [], taken: ["qwen", "qwen-2"], table: { "qwen@PATH": "/x/qwen", "goose@PATH": "/x/qwen" } },
  {
    folders: [],
    taken: Array.from({ length: 99 }, (_, i) => (i === 0 ? "omp" : `omp-${i + 1}`)),
    table: { "omp@PATH": "/x/omp" },
  },
];
const agents = [];
for (const item of agentCases) {
  const rows = await Effect.runPromise(
    scanAcpAgents({
      folders: item.folders,
      takenIds: new Set(item.taken),
      home: "/home/me",
      platform: "darwin",
      resolve: lookup(item.table) as any,
    }),
  );
  agents.push({ ...item, rows });
}

// ---- ProviderDiscovery -------------------------------------------------------------------------------------

const cache = mkdtempSync(join(tmpdir(), "client-b-catalog-"));
mkdirSync(join(cache, "opencode"), { recursive: true });
const catalogFile = join(cache, "opencode", "models.json");
writeFileSync(
  catalogFile,
  JSON.stringify({
    ollama: { models: { "llama3:8b": { limit: { context: 8192, output: 2048 } } } },
    openai: { models: { "gpt-x": { limit: { context: 128000 } } } },
  }),
);
// Newer than any other catalog file of this computer (the confined cache of OpenCode), so this one is read.
const future = new Date(Date.now() + 365 * 24 * 3600 * 1000);
utimesSync(catalogFile, future, future);

const json = (value: unknown): Answer => ({ body: JSON.stringify(value) });
let settings = { enabled: true, addresses: [] as string[], folders: [] as string[], hiddenIds: [] as string[] };
let customProviders: any[] = [];
let customAgents: { id: string }[] = [];
const detection = await Effect.runPromise(
  createProviderDetection({
    settings: { get: () => settings },
    customProviders: { configs: () => customProviders },
    customAgents: { configs: () => customAgents },
    catalog: new ModelReleaseCatalog({ XDG_CACHE_HOME: cache } as any, "/nowhere"),
    scanAgents: (input) =>
      scanAcpAgents({
        ...input,
        home: "/home/me",
        platform: "darwin",
        resolve: lookup({ "goose@PATH": "/usr/bin/goose", "qwen@/f": "/f/qwen" }) as any,
      }),
  }),
);

type Step = Record<string, any>;
const steps: Step[] = [
  {
    do: "routes",
    routes: {
      "GET /v1/models": json({ data: [{ id: "llama3:8b" }, { id: "gpt-x", context_length: 4096 }, { id: "plain" }] }),
    },
  },
  { do: "scanModelServers" },
  {
    do: "settings",
    settings: {
      enabled: true,
      addresses: ["{origin}/v1", " {origin}/v1/ ", "http://u:p@{host}/v1", "ftp://x", "", "{origin}/other"],
      folders: [],
      hiddenIds: [],
    },
  },
  { do: "providers", providers: [{ id: "server-127-0-0-1", baseUrl: "http://x/v1", apiKey: null, headers: [] }] },
  { do: "scanModelServers" },
  { do: "routes", routes: { "GET /v1/models": json({ data: [] }), "GET /api/version": json({ version: "1.0" }) } },
  { do: "scanModelServers" },
  { do: "settings", settings: { enabled: false, addresses: ["{origin}/v1"], folders: ["/f"], hiddenIds: [] } },
  { do: "scanModelServers" },
  { do: "scanAgents" },
  { do: "settings", settings: { enabled: true, addresses: [], folders: ["/f"], hiddenIds: [] } },
  { do: "agents", agents: [{ id: "goose" }] },
  { do: "scanAgents" },
  {
    do: "routes",
    routes: { "GET /v1/models": json({ data: [{ id: "llama3:8b" }, { id: "x", limit: { context: 2048 } }] }) },
  },
  {
    do: "providers",
    providers: [
      {
        id: "saved",
        baseUrl: "{origin}/v1",
        apiKey: "saved-key",
        headers: [
          { name: "X-Team", value: "t" },
          { name: "X-Other", value: "o" },
        ],
      },
    ],
  },
  { do: "discover", input: { baseUrl: "{origin}/v1" } },
  {
    do: "discover",
    input: {
      baseUrl: "{origin}/v1/",
      savedProviderId: "saved",
      headers: [
        { name: "X-Team", value: "" },
        { name: "X-New", value: "" },
      ],
    },
  },
  {
    do: "discover",
    input: {
      baseUrl: "{origin}/v1",
      apiKey: "typed",
      savedProviderId: "saved",
      headers: [{ name: "X-Team", value: "mine" }],
    },
  },
  { do: "discover", input: { baseUrl: "http://127.0.0.1:9/v1", savedProviderId: "saved" } },
  { do: "routes", routes: { "GET /v1/models": { status: 401, body: "no" } } },
  { do: "discover", input: { baseUrl: "{origin}/v1" } },
  { do: "routes", routes: { "GET /v1/models": { status: 403, body: "no" } } },
  { do: "discover", input: { baseUrl: "{origin}/v1" } },
  { do: "routes", routes: { "GET /v1/models": { status: 500, body: "boom" } } },
  { do: "discover", input: { baseUrl: "{origin}/v1" } },
  {
    do: "routes",
    routes: { "GET /v1/models": { status: 302, headers: [["Location", "http://elsewhere/"]], body: "" } },
  },
  { do: "discover", input: { baseUrl: "{origin}/v1" } },
  { do: "routes", routes: { "GET /v1/models": { body: "not json" } } },
  { do: "discover", input: { baseUrl: "{origin}/v1" } },
  { do: "routes", routes: { "GET /v1/models": json([{ id: "a" }]) } },
  { do: "discover", input: { baseUrl: "{origin}/v1" } },
  { do: "routes", routes: { "GET /v1/models": json({ data: "x" }) } },
  { do: "discover", input: { baseUrl: "{origin}/v1" } },
  { do: "routes", routes: { "GET /v1/models": { body: `{"data":[],"pad":"${"x".repeat(1024 * 1024)}"}` } } },
  { do: "discover", input: { baseUrl: "{origin}/v1" } },
  { do: "routes", routes: { "GET /base/models": json({ data: [{ id: "q" }] }) } },
  { do: "discover", input: { baseUrl: "{origin}/base?x=1" } },
];

const recorded: unknown[] = [];
for (const step of steps) {
  requests = [];
  let result: unknown;
  switch (step.do) {
    case "routes":
      routes = fill(step.routes);
      break;
    case "settings":
      settings = fill(step.settings);
      break;
    case "providers":
      customProviders = fill(step.providers);
      break;
    case "agents":
      customAgents = step.agents;
      break;
    case "scanModelServers":
      result = await settle(() => Effect.runPromise(detection.scanModelServers()));
      break;
    case "scanAgents":
      result = await settle(() => Effect.runPromise(detection.scanAgents()));
      break;
    case "discover":
      result = await settle(() => Effect.runPromise(detection.discoverModels(parseDiscoverModels(fill(step.input)))));
      break;
  }
  recorded.push(placeholders({ ...step, ...(result === undefined ? {} : { result }), requests: [...requests].sort() }));
}
await Effect.runPromise(detection.close());
rmSync(cache, { recursive: true, force: true });
for (const socket of sockets) socket.destroy();
server.close();

const file = resolve(import.meta.dir, "../fixtures/client-b-provider-detection.json");
writeFileSync(file, `${JSON.stringify({ parsers, agents, steps: recorded }, null, 1)}\n`);
console.log(`recorded ${parsers.length} parser cases, ${agents.length} agent scans, ${recorded.length} steps`);
process.exit(0);
