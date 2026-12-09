// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: readings are JSON from both readers; the test compares them as plain values.
import { createServer, type IncomingHttpHeaders } from "node:http";
import type { AddressInfo } from "node:net";
import { Effect } from "effect";
import { afterAll, beforeAll, describe, expect, it, vi } from "vitest";
import {
  type Measurement,
  type MeasureOptions,
  type MeasureTarget,
  measureServer,
  measureServerInTypeScript,
} from "../local-model-servers/server-measure";
import { serverCredentials } from "../local-model-servers/server-read";
import { RustBridgeRpcError, RustBridgeUnavailableError } from "./client";
import { measureServerInRust, type ServicesRpc, type ServicesSource } from "./services";
import { ServicesProbe, servicesProbeBinary } from "./test-support/services-probe";

// ---- a model server on 127.0.0.1 ---------------------------------------------------------------------------------------
interface Route {
  readonly status?: number;
  readonly headers?: Record<string, string>;
  readonly body?: unknown;
  readonly delayMs?: number;
  /** Take the request and never answer. */
  readonly silent?: boolean;
  /** Send the body in chunks, with no Content-Length. */
  readonly chunked?: boolean;
}

interface Seen {
  readonly path: string;
  readonly headers: IncomingHttpHeaders;
}

interface TestServer {
  readonly origin: string;
  readonly seen: Seen[];
  close(): Promise<void>;
}

async function startServer(routes: Record<string, Route>): Promise<TestServer> {
  const seen: Seen[] = [];
  const server = createServer((request, response) => {
    const path = request.url ?? "/";
    seen.push({ path, headers: request.headers });
    const route = routes[path] ?? { status: 404 };
    setTimeout(() => {
      if (route.silent) return;
      const body =
        typeof route.body === "string" ? route.body : route.body === undefined ? "" : JSON.stringify(route.body);
      const headers: Record<string, string> = { ...route.headers };
      if (!route.chunked && headers["content-length"] === undefined)
        headers["content-length"] = String(Buffer.byteLength(body));
      response.writeHead(route.status ?? 200, headers);
      response.end(body);
    }, route.delayMs ?? 0);
  });
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  const { port } = server.address() as AddressInfo;
  return {
    origin: `http://127.0.0.1:${port}`,
    seen,
    close: () =>
      new Promise<void>((resolve) => {
        server.closeAllConnections();
        server.close(() => resolve());
      }),
  };
}

async function closedPort(): Promise<number> {
  const server = await startServer({});
  const port = Number(new URL(server.origin).port);
  await server.close();
  return port;
}

// ---- cases ----------------------------------------------------------------------------------------------------------------
const LIMIT = 1024 * 1024;
const MODELS = {
  object: "list",
  data: [
    { id: "llama3:8b" },
    { id: " qwen ", context_length: 32768, architecture: { input_modalities: ["image", "file"] } },
    { id: "llama3:8b" },
    { id: "big", limit: { context: 128000, output: 4096 }, reasoning: { supported_efforts: ["high", "low", "bogus"] } },
  ],
};
const OLLAMA: Record<string, Route> = {
  "/v1/models": { body: MODELS },
  "/api/version": { body: { version: "0.5.7" } },
  "/api/tags": { body: { models: [{ name: "llama3:8b" }] } },
  "/api/ps": {
    body: {
      models: [
        { name: "llama3:8b", size: 5000, size_vram: 4000, expires_at: "2026-12-09T10:00:00Z" },
        { model: "qwen", size_vram: 1000 },
      ],
    },
  },
};
const GENERIC: Record<string, Route> = { "/v1/models": { body: MODELS } };
const VLLM_METRICS = [
  "# TYPE vllm:num_requests_running gauge",
  'vllm:num_requests_running{model_name="m"} 3',
  'vllm:num_requests_waiting{model_name="m"} 2',
  'vllm:kv_cache_usage_perc{model_name="m"} 0.4567',
  "",
].join("\n");
const NVIDIA_METRICS = [
  'nvidia_smi_index{uuid="GPU-1"} 0',
  'nvidia_smi_gpu_info{uuid="GPU-1",name="RTX 4090"} 1',
  'nvidia_smi_utilization_gpu_ratio{uuid="GPU-1"} 0.42',
  'nvidia_smi_memory_used_bytes{uuid="GPU-1"} 1073741824',
  'nvidia_smi_memory_total_bytes{uuid="GPU-1"} 25769803776',
  "",
].join("\n");

interface Case {
  readonly name: string;
  readonly routes?: Record<string, Route>;
  readonly gpu?: Record<string, Route>;
  /** The GPU status is on the model server itself (same origin, so the key goes there too). */
  readonly gpuOnServer?: string;
  readonly key?: string;
  readonly base?: (origin: string, closed: number) => string;
  readonly options?: Partial<MeasureOptions>;
}

const cases: Case[] = [
  {
    name: "ollama with a key, saved headers and a JSON GPU status on another origin",
    key: "sk-test",
    routes: OLLAMA,
    gpu: {
      "/gpu": {
        body: { gpus: [{ index: 0, name: "RTX", utilization: 50, memoryUsedMb: 1024, memoryTotalMb: 8192 }] },
      },
    },
  },
  { name: "ollama known kind", routes: OLLAMA, options: { knownKind: "ollama", knownVersion: "0.5.0" } },
  {
    name: "lm studio",
    routes: {
      ...GENERIC,
      "/api/v0/models": {
        body: {
          data: [
            { id: "a", state: "loaded" },
            { id: "b", state: "not-loaded" },
          ],
        },
      },
    },
  },
  {
    name: "vllm",
    routes: {
      ...GENERIC,
      "/metrics": { body: VLLM_METRICS, headers: { "content-type": "text/plain" } },
      "/version": { body: { version: "0.6.3" } },
    },
  },
  { name: "generic openai server", routes: GENERIC },
  { name: "unauthorized with a key", key: "sk", routes: { "/v1/models": { status: 401 } } },
  { name: "forbidden without a key", routes: { "/v1/models": { status: 403 } } },
  { name: "server error", routes: { "/v1/models": { status: 500 } } },
  {
    name: "redirect",
    key: "sk",
    routes: { "/v1/models": { status: 302, headers: { location: "http://127.0.0.1:1/v1/models" } } },
  },
  { name: "no model list", routes: { "/v1/models": { body: "not json" } } },
  {
    name: "declared body over the limit",
    routes: { "/v1/models": { headers: { "content-length": String(LIMIT + 1) }, body: "{}" } },
  },
  { name: "streamed body over the limit", routes: { "/v1/models": { chunked: true, body: " ".repeat(LIMIT + 1) } } },
  {
    name: "body of exactly the limit",
    routes: { "/v1/models": { chunked: true, body: '{"data":[]}'.padEnd(LIMIT, " ") } },
  },
  { name: "no answer in time", routes: { "/v1/models": { silent: true } }, options: { timeoutMs: 300 } },
  { name: "slow kind probes", routes: { ...GENERIC, "/api/version": { status: 404, delayMs: 200 } } },
  {
    name: "nvidia exporter GPU status",
    routes: GENERIC,
    gpu: { "/gpu": { body: NVIDIA_METRICS, headers: { "content-type": "text/plain" } } },
  },
  { name: "GPU status error", routes: GENERIC, gpu: { "/gpu": { status: 500 } } },
  { name: "GPU status not understood", routes: GENERIC, gpu: { "/gpu": { body: "nothing" } } },
  {
    name: "GPU status on the server gets the key",
    key: "sk-gpu",
    routes: { ...GENERIC, "/gpu": { body: { gpus: [{ name: "A100" }] } } },
    gpuOnServer: "/gpu",
  },
  { name: "refused connection", base: (_origin, closed) => `http://127.0.0.1:${closed}/v1` },
  { name: "base URL that is not a URL", base: () => "not a url" },
  { name: "base URL that is not http", base: () => "ftp://127.0.0.1/v1" },
];

interface Prepared {
  readonly target: MeasureTarget;
  readonly options: MeasureOptions;
  readonly servers: TestServer[];
}

async function prepare(entry: Case, closed: number): Promise<Prepared> {
  const server = await startServer(entry.routes ?? {});
  const gpu = entry.gpu ? await startServer(entry.gpu) : undefined;
  const baseUrl = entry.base ? entry.base(server.origin, closed) : `${server.origin}/v1`;
  const headers = entry.key ? [{ name: "X-Team", value: "blue" }] : [];
  const gpuStatusUrl = gpu ? `${gpu.origin}/gpu` : entry.gpuOnServer ? `${server.origin}${entry.gpuOnServer}` : null;
  const credentials = serverCredentials(baseUrl, entry.key ?? null, headers);
  const target: MeasureTarget = {
    baseUrl,
    credentials,
    gpuStatusUrl,
    gpuCredentials: entry.gpuOnServer ? credentials : null,
  };
  const options: MeasureOptions = { timeoutMs: 3000, knownKind: null, knownVersion: null, ...entry.options };
  return { target, options, servers: gpu ? [server, gpu] : [server] };
}

/** The requests the servers got, in a fixed order: path, key, saved header and Accept. */
function requestsOf(servers: TestServer[]): string[] {
  const out = servers.flatMap((server, index) =>
    server.seen.map(
      (seen) =>
        `${index}${seen.path} auth=${seen.headers.authorization ?? "-"} team=${seen.headers["x-team"] ?? "-"} accept=${seen.headers.accept ?? "-"}`,
    ),
  );
  for (const server of servers) server.seen.length = 0;
  return out.sort();
}

/** The reading as JSON text, with the time of the answer hidden (it is measured, so it differs from read to read). */
function comparable(reading: Measurement): string {
  return JSON.stringify({
    ...reading,
    responseMs: typeof reading.responseMs === "number" ? "<ms>" : reading.responseMs,
  });
}

// ---- the TypeScript call site --------------------------------------------------------------------------------------------
const reading = (overrides: Partial<Measurement> = {}): Measurement =>
  ({
    online: true,
    unauthorized: false,
    models: [],
    kind: "openai",
    version: null,
    error: null,
    responseMs: 1,
    availableModels: 0,
    loadedModels: null,
    modelMemoryBytes: null,
    metrics: [],
    gpus: null,
    gpuFormat: null,
    gpuError: null,
    ...overrides,
  }) as Measurement;

const fakeSource =
  (request: (method: string, params: unknown) => Promise<unknown>): ServicesSource =>
  async () =>
    ({ request: (method: string, params: unknown) => request(method, params) }) as unknown as ServicesRpc;

describe("local model server call site and the services source", () => {
  let server: TestServer;
  let target: MeasureTarget;
  const options: MeasureOptions = { timeoutMs: 2000, knownKind: null, knownVersion: null };
  beforeAll(async () => {
    server = await startServer(GENERIC);
    target = { baseUrl: `${server.origin}/v1`, credentials: null, gpuStatusUrl: null, gpuCredentials: null };
  });
  afterAll(() => server.close());

  it("reads in TypeScript when the flag is off", async () => {
    const measured = await Effect.runPromise(measureServer(target, options));
    expect(measured.online).toBe(true);
    expect(requestsOf([server]).some((line) => line.startsWith("0/v1/models "))).toBe(true);
  });

  it("uses the Rust reading and sends the target and options as they are", async () => {
    const calls: Array<{ method: string; params: unknown }> = [];
    const rust = fakeSource(async (method, params) => {
      calls.push({ method, params });
      return reading({ kind: "vllm" });
    });
    const keyed: MeasureTarget = { ...target, credentials: serverCredentials(target.baseUrl, "sk", []) };
    const measured = await Effect.runPromise(measureServer(keyed, options, rust));
    expect(measured.kind).toBe("vllm");
    expect(calls).toEqual([{ method: "services:models.measureServer", params: { target: keyed, options } }]);
    expect(requestsOf([server])).toEqual([]);
  });

  it("reads in TypeScript when Rust did not run the call, and reports other Rust failures", async () => {
    for (const error of [
      new RustBridgeUnavailableError("not ready"),
      new RustBridgeRpcError(-32601, "Unknown method."),
    ]) {
      const onFailure = vi.fn();
      const viaRust = await measureServerInRust(
        fakeSource(() => Promise.reject(error)),
        target,
        options,
        onFailure,
      );
      expect(viaRust).toBeUndefined();
      expect(onFailure).not.toHaveBeenCalled();
    }
    const onFailure = vi.fn();
    const bad = fakeSource(() =>
      Promise.reject(new RustBridgeRpcError(-32602, "Parameter timeoutMs must be a whole number.")),
    );
    expect(await measureServerInRust(bad, target, options, onFailure)).toBeUndefined();
    expect(onFailure).toHaveBeenCalledWith(new Error("Parameter timeoutMs must be a whole number."));
    const measured = await Effect.runPromise(measureServer(target, options, bad));
    expect(measured.online).toBe(true);
    expect(requestsOf([server]).some((line) => line.startsWith("0/v1/models "))).toBe(true);
  });
});

// ---- the TypeScript reader and the Rust reader on the same servers ---------------------------------------------------
describe.skipIf(!servicesProbeBinary)("local model servers read by Rust (services-probe)", () => {
  let probe: ServicesProbe | undefined;
  const rust: ServicesSource = async () => probe as unknown as ServicesRpc;
  beforeAll(() => {
    probe = new ServicesProbe(servicesProbeBinary as string);
  });
  afterAll(() => probe?.stop());

  it("gives the same readings, texts and requests as the TypeScript reader", async () => {
    const closed = await closedPort();
    const problems: string[] = [];
    for (const entry of cases) {
      const prepared = await prepare(entry, closed);
      try {
        const typescript = await Effect.runPromise(measureServerInTypeScript(prepared.target, prepared.options));
        const typescriptRequests = requestsOf(prepared.servers);
        const failures: unknown[] = [];
        const viaRust = await measureServerInRust(rust, prepared.target, prepared.options, (error) =>
          failures.push(error),
        );
        const rustRequests = requestsOf(prepared.servers);
        if (!viaRust) problems.push(`${entry.name}: Rust gave no reading (${String(failures[0])})`);
        else if (comparable(typescript) !== comparable(viaRust))
          problems.push(`${entry.name}:\n  typescript ${comparable(typescript)}\n  rust       ${comparable(viaRust)}`);
        if (JSON.stringify(typescriptRequests) !== JSON.stringify(rustRequests))
          problems.push(
            `${entry.name} requests:\n  typescript ${typescriptRequests.join(" | ")}\n  rust       ${rustRequests.join(" | ")}`,
          );
      } finally {
        await Promise.all(prepared.servers.map((server) => server.close()));
      }
    }
    expect(problems).toEqual([]);
  }, 120_000);
});
