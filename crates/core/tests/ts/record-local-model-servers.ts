// biome-ignore-all lint: recorder script, run by hand with bun; it feeds loose values to the code under test.
// Records the TS behavior of `localModelServers` for the Rust parity tests of
// `crates/core/src/channels/local_model_servers.rs` (CLIENT-B): the input parsers, the contract helpers and the
// `LocalModelServerMonitor` (real `measureServer`, TypeScript path) against a local raw HTTP mock. Every request to
// another address is refused here (no real model server is read), and the Rust test does the same.
// Run from the repo root, with CODEBOT_RUST_SERVICES unset:
//   $OBC/tools/heavy.sh bun crates/core/tests/ts/record-local-model-servers.ts
import { writeFileSync } from "node:fs";
import { createServer, type Server, type Socket } from "node:net";
import { resolve } from "node:path";
import { Effect } from "effect";
import {
  isLocalNetworkAddress,
  localModelServerDisplayUrl,
  localModelServerMonitored,
} from "../../../../packages/contracts/src/ipc-local-model-servers";
import { customProviderEndpointKey } from "../../../../packages/contracts/src/ipc-provider-detection";
import { runCauseEffect } from "../../../../src/backend/effect-boundary";
import {
  parseLocalModelServerRefresh,
  parseLocalModelServerScan,
  parseLocalModelServerTest,
  parseLocalModelServerWatch,
  parseSaveLocalModelServerSettings,
} from "../../../../src/main/ipc/local-model-servers-inputs";
import { LocalModelServerMonitor } from "../../../../src/main/local-model-servers/monitor";
import { suggestServerId } from "../../../../src/main/provider-detection";

if (process.env.CODEBOT_RUST_SERVICES)
  throw new Error("Unset CODEBOT_RUST_SERVICES: the TypeScript reader is the oracle.");

function outcome(run: () => unknown): unknown {
  try {
    return { ok: run() ?? null };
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

function serve(): Promise<{ server: Server; origin: string; sockets: Set<Socket> }> {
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
  return new Promise((done) =>
    server.listen(0, "127.0.0.1", () => {
      const address = server.address();
      const port = typeof address === "object" && address ? address.port : 0;
      done({ server, origin: `http://127.0.0.1:${port}`, sockets });
    }),
  );
}

const mock = await serve();
const ORIGIN = mock.origin;
const HOST = ORIGIN.slice("http://".length);

// Only the mock answers: every other address is refused (the user's own model servers are never read).
const realFetch = globalThis.fetch;
globalThis.fetch = (async (input: any, init?: any) => {
  const url = new URL(typeof input === "string" ? input : input instanceof URL ? input.href : input.url);
  if (url.origin !== ORIGIN) {
    throw Object.assign(new TypeError("fetch failed"), { cause: { code: "ECONNREFUSED" } });
  }
  return realFetch(input, init);
}) as typeof fetch;

/** `{origin}` and `{host}` in fixture values. */
function fill(value: unknown): any {
  if (typeof value === "string") return value.replaceAll("{origin}", ORIGIN).replaceAll("{host}", HOST);
  if (Array.isArray(value)) return value.map(fill);
  if (value && typeof value === "object")
    return Object.fromEntries(Object.entries(value).map(([k, v]) => [k, fill(v)]));
  return value;
}

/** The reverse of `fill`, and every `responseMs` number is 0 (timing). */
function placeholders(value: unknown, key = ""): any {
  if (typeof value === "string") return value.replaceAll(ORIGIN, "{origin}").replaceAll(HOST, "{host}");
  if (typeof value === "number" && key === "responseMs") return 0;
  if (Array.isArray(value)) return value.map((item) => placeholders(item));
  if (value && typeof value === "object")
    return Object.fromEntries(Object.entries(value).map(([k, v]) => [k, placeholders(v, k)]));
  return value;
}

// ---- parsers and helpers -----------------------------------------------------------------------------------

const long = (n: number) => "x".repeat(n);
const testInputs: unknown[] = [
  null,
  [],
  {},
  { baseUrl: "http://127.0.0.1:11434/v1" },
  { baseUrl: " http://127.0.0.1:11434/v1 ", name: "  My server  " },
  { baseUrl: "http://127.0.0.1:11434/v1", name: "" },
  { baseUrl: "http://127.0.0.1:11434/v1", name: long(161) },
  { baseUrl: "http://127.0.0.1:11434/v1", name: 3 },
  { baseUrl: "ftp://x" },
  { baseUrl: "http://u:p@host/v1" },
  { baseUrl: "not a url" },
  { baseUrl: "http://h/v1", apiKey: "  sk-1  " },
  { baseUrl: "http://h/v1", apiKey: "" },
  { baseUrl: "http://h/v1", apiKey: 4 },
  { baseUrl: "http://h/v1", gpuStatusUrl: "http://h:9400/metrics", gpuStatusUsesKey: true },
  { baseUrl: "http://h/v1", gpuStatusUrl: "http://other:9400/metrics", gpuStatusUsesKey: true },
  { baseUrl: "http://h/v1", gpuStatusUrl: "http://other:9400/metrics", gpuStatusUsesKey: false },
  { baseUrl: "http://h/v1", gpuStatusUrl: "  ", gpuStatusUsesKey: true },
  { baseUrl: "http://h/v1", gpuStatusUrl: "ftp://x" },
  { baseUrl: "http://h/v1", gpuStatusUrl: 3 },
  { baseUrl: "http://h/v1", gpuStatusUrl: "http://u:p@h/x" },
  { baseUrl: "http://h/v1", savedProviderId: "ok-id" },
  { baseUrl: "http://h/v1", savedProviderId: "Bad Id" },
  { baseUrl: "http://h/v1", savedProviderId: "codex" },
  { baseUrl: "http://h/v1", savedProviderId: null },
];
const saveInputs: unknown[] = [
  null,
  { id: "srv" },
  { id: "srv", settings: {} },
  { id: "srv", settings: { monitored: true } },
  { id: "srv", settings: { monitored: "yes" } },
  { id: "srv", settings: { gpuStatusUrl: "http://h:9400/m", gpuStatusUsesKey: true, monitored: false } },
  { id: "srv", settings: { gpuStatusUsesKey: true } },
  { id: "srv", settings: { gpuStatusUrl: "http://h:9400/m", gpuStatusUsesKey: "x" } },
  { id: "srv", settings: { gpuStatusUrl: "", gpuStatusUsesKey: true } },
  { id: "Bad", settings: {} },
  { settings: {} },
  { id: "srv", settings: [] },
];
const scanInputs: unknown[] = [null, {}, { host: "" }, { host: "  box.local  " }, { host: long(256) }, { host: 3 }];
const refreshInputs: unknown[] = [null, {}, { id: null }, { id: "srv" }, { id: "Bad" }, { id: 3 }];
const watchInputs: unknown[] = [
  null,
  { watchId: "w", mode: "visible" },
  { watchId: "w", mode: "hidden" },
  { watchId: "w", mode: "off" },
  { watchId: "w", mode: "other" },
  { watchId: "", mode: "off" },
  { watchId: long(81), mode: "off" },
  { mode: "off" },
];
const names = [
  "Ollama",
  "My Server!!",
  "--x--",
  "",
  "   ",
  "Ünïcode Server",
  "codex",
  "opencode",
  "taken",
  long(200),
  `${long(123)}-abc`,
  "ollama-127.0.0.1",
];
const addresses = [
  "http://127.0.0.1:11434/v1",
  "http://localhost/v1",
  "http://10.1.2.3/v1",
  "http://172.16.0.1/v1",
  "http://172.32.0.1/v1",
  "http://192.168.1.2/v1",
  "http://169.254.1.1/v1",
  "http://100.64.0.1/v1",
  "http://100.128.0.1/v1",
  "http://8.8.8.8/v1",
  "http://[::1]:8000/v1",
  "http://[fd00::1]/v1",
  "http://[fe80::1]/v1",
  "http://[2001:db8::1]/v1",
  "http://gpu-box/v1",
  "http://gpu.local/v1",
  "http://gpu.home.arpa/v1",
  "http://box.ts.net/v1",
  "https://api.example.com/v1",
  "ftp://x",
  "not a url",
  " http://box.lan:8080/v1/// ",
  "https://Example.COM:443/v1/",
];

const parsers = {
  test: testInputs.map((input) => ({ input, ...(outcome(() => parseLocalModelServerTest(input)) as object) })),
  save: saveInputs.map((input) => ({ input, ...(outcome(() => parseSaveLocalModelServerSettings(input)) as object) })),
  scan: scanInputs.map((input) => ({ input, ...(outcome(() => parseLocalModelServerScan(input)) as object) })),
  refresh: refreshInputs.map((input) => ({ input, ...(outcome(() => parseLocalModelServerRefresh(input)) as object) })),
  watch: watchInputs.map((input) => ({ input, ...(outcome(() => parseLocalModelServerWatch(input)) as object) })),
};
const helpers = {
  suggest: names.map((name) => ({ name, id: suggestServerId(name, new Set(["taken", "ollama", "ollama-2"])) })),
  addresses: addresses.map((address) => ({
    address,
    local: isLocalNetworkAddress(address),
    monitored: localModelServerMonitored({}, address),
    monitoredOff: localModelServerMonitored({ monitored: false }, address),
    display: localModelServerDisplayUrl(address),
    key: customProviderEndpointKey(address),
  })),
};

// ---- monitor scenarios ---------------------------------------------------------------------------------------

const json = (value: unknown): Answer => ({ body: JSON.stringify(value) });
const OLLAMA: Record<string, Answer> = {
  "GET /v1/models": json({ data: [{ id: "llama3:8b" }, { id: "qwen", context_length: 32768 }] }),
  "GET /api/version": json({ version: "0.5.1" }),
  "GET /api/tags": json({ models: [] }),
  "GET /api/ps": json({
    models: [{ name: "llama3:8b", size: 100, size_vram: 50, expires_at: "2026-12-10T10:00:00Z" }],
  }),
};
const GENERIC: Record<string, Answer> = { "GET /v1/models": json({ data: [{ id: "m1" }] }) };
const LOCKED: Record<string, Answer> = { "GET /v1/models": { status: 401, body: "no" } };
const BROKEN: Record<string, Answer> = { "GET /v1/models": { status: 500, body: "boom" } };

const entry = (id: string, extra: Record<string, unknown> = {}) => ({
  id,
  name: id.toUpperCase(),
  baseUrl: "{origin}/v1",
  apiKey: null,
  headers: [],
  settings: {},
  ...extra,
});

type Step = Record<string, any>;
const scenarios: { name: string; steps: Step[] }[] = [
  {
    name: "a watched server is read, then read again when due",
    steps: [
      { do: "routes", routes: OLLAMA },
      { do: "entries", entries: [entry("box"), entry("far", { baseUrl: "https://api.example.com/v1" })] },
      { do: "clock", now: 1000 },
      { do: "statuses" },
      { do: "subscribe", name: "a", visibility: "visible" },
      { do: "fire" },
      { do: "statuses" },
      { do: "clock", now: 5000 },
      { do: "subscribe", name: "b", visibility: "hidden" },
      { do: "clock", now: 11000 },
      { do: "fire" },
      { do: "visibility", name: "a", visibility: "hidden" },
      { do: "unsubscribe", name: "a" },
      { do: "unsubscribe", name: "b" },
      { do: "statuses" },
    ],
  },
  {
    name: "failures back off, a refresh resets them",
    steps: [
      { do: "routes", routes: BROKEN },
      { do: "entries", entries: [entry("box", { apiKey: "sk-1", headers: [{ name: "X-Team", value: "t1" }] })] },
      { do: "clock", now: 0 },
      { do: "subscribe", name: "a", visibility: "visible" },
      { do: "fire" },
      { do: "clock", now: 10000 },
      { do: "fire" },
      { do: "clock", now: 30000 },
      { do: "fire" },
      { do: "clock", now: 70000 },
      { do: "fire" },
      { do: "clock", now: 130000 },
      { do: "fire" },
      { do: "routes", routes: GENERIC },
      { do: "refresh", id: "box" },
      { do: "refresh", id: "other" },
      { do: "refresh", id: null },
      { do: "close" },
      { do: "statuses" },
    ],
  },
  {
    name: "a changed address starts again, a removed server is forgotten, unwatched servers stay off",
    steps: [
      { do: "routes", routes: GENERIC },
      { do: "entries", entries: [entry("box"), entry("cloud", { settings: { monitored: false } })] },
      { do: "clock", now: 100 },
      { do: "refresh", id: null },
      {
        do: "entries",
        entries: [entry("box", { baseUrl: "{origin}/v1/" }), entry("cloud", { settings: { monitored: false } })],
      },
      { do: "statuses" },
      { do: "entries", entries: [] },
      { do: "statuses" },
      {
        do: "entries",
        entries: [
          entry("box", {
            settings: { monitored: true, gpuStatusUrl: "{origin}/gpu", gpuStatusUsesKey: true },
            apiKey: "k",
          }),
        ],
      },
      { do: "routes", routes: { ...GENERIC, "GET /gpu": json({ gpus: [{ index: 0, name: "A", utilization: 50 }] }) } },
      { do: "refresh", id: null },
    ],
  },
  {
    name: "the setup form test and the host scan",
    steps: [
      { do: "routes", routes: OLLAMA },
      {
        do: "entries",
        entries: [entry("ollama", { apiKey: "saved-key", headers: [{ name: "X-Saved", value: "s" }] })],
      },
      { do: "test", input: { baseUrl: "{origin}/v1" } },
      { do: "test", input: { baseUrl: "{origin}/v1", name: "Ollama", savedProviderId: "ollama" } },
      { do: "test", input: { baseUrl: "{origin}/v1", apiKey: "typed", savedProviderId: "ollama" } },
      { do: "test", input: { baseUrl: "http://127.0.0.1:9/v1", savedProviderId: "ollama" } },
      { do: "routes", routes: LOCKED },
      { do: "test", input: { baseUrl: "{origin}/v1", name: "Locked" } },
      { do: "scanHost", host: "{host}" },
      { do: "routes", routes: GENERIC },
      { do: "scanHost", host: "{origin}/v1" },
      { do: "routes", routes: OLLAMA },
      { do: "scanHost", host: "{host}" },
      { do: "scanHost", host: "bad host" },
      { do: "scanHost", host: "ftp://x" },
    ],
  },
];

async function runScenario(steps: Step[]) {
  let entries: any[] = [];
  let clock = 0;
  let pending: { run: () => void; delay: number; cancelled: boolean } | null = null;
  let scheduled: number[] = [];
  const emitted: unknown[] = [];
  const monitor = new LocalModelServerMonitor({
    entries: () => entries,
    now: () => clock,
    schedule: (run, delayMs) => {
      const timer = { run, delay: delayMs, cancelled: false };
      pending = timer;
      scheduled.push(delayMs);
      return () => {
        timer.cancelled = true;
      };
    },
  });
  const subscriptions = new Map<string, ReturnType<typeof monitor.subscribe>>();
  const out: unknown[] = [];
  for (const step of steps) {
    requests = [];
    scheduled = [];
    emitted.length = 0;
    let result: unknown;
    switch (step.do) {
      case "routes":
        routes = fill(step.routes);
        break;
      case "entries":
        entries = fill(step.entries);
        break;
      case "clock":
        clock = step.now;
        break;
      case "statuses":
        result = { ok: monitor.statuses() };
        break;
      case "subscribe":
        subscriptions.set(
          step.name,
          monitor.subscribe((statuses) => emitted.push(statuses), step.visibility),
        );
        break;
      case "visibility":
        subscriptions.get(step.name)?.setVisibility(step.visibility);
        break;
      case "unsubscribe":
        subscriptions.get(step.name)?.close();
        break;
      case "refresh":
        result = { ok: await Effect.runPromise(monitor.refresh(step.id)) };
        break;
      case "test":
        result = { ok: await Effect.runPromise(monitor.test(parseLocalModelServerTest(fill(step.input)))) };
        break;
      case "scanHost":
        try {
          result = {
            ok: await runCauseEffect(monitor.scanHost(parseLocalModelServerScan({ host: fill(step.host) }).host)),
          };
        } catch (error) {
          result = { error: (error as Error).message };
        }
        break;
      case "fire": {
        const timer = pending as { run: () => void; cancelled: boolean } | null;
        if (timer && !timer.cancelled) {
          pending = null;
          timer.run();
        }
        await Effect.runPromise(monitor.settled());
        break;
      }
      case "close":
        await Effect.runPromise(monitor.close());
        break;
    }
    out.push(
      placeholders({
        ...step,
        ...(result === undefined ? {} : { result }),
        emitted: emitted.length,
        lastEmitted: emitted.at(-1) ?? null,
        scheduled: [...scheduled],
        armed: monitor.timerArmed(),
        subscribers: monitor.subscriberCount(),
        requests: [...requests].sort(),
      }),
    );
  }
  await Effect.runPromise(monitor.close());
  return out;
}

const recorded = [];
for (const scenario of scenarios) recorded.push({ name: scenario.name, steps: await runScenario(scenario.steps) });

for (const socket of mock.sockets) socket.destroy();
mock.server.close();
const file = resolve(import.meta.dir, "../fixtures/client-b-local-model-servers.json");
writeFileSync(file, `${JSON.stringify({ parsers, helpers, scenarios: recorded }, null, 1)}\n`);
console.log(`recorded ${recorded.length} monitor scenarios`);
process.exit(0);
