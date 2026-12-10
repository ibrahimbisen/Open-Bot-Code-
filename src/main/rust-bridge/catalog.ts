// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: replies are JSON from the Rust catalog; the typed wrappers name the shapes the fixtures pin.
// biome-ignore-all lint/plugin: the request method is generic JSON in and out, like RustBridgeClient.request.
import { existsSync } from "node:fs";
import { join } from "node:path";
import { createCodeBotLogger } from "@codebot/logging";
import { Effect } from "effect";
import { closeSharedSyncCatalog, sharedSyncCatalog } from "./catalog-sync";
import {
  type RequestOptions,
  RustBridgeBusyError,
  RustBridgeClient,
  RustBridgeCrashError,
  RustBridgeRpcError,
  RustBridgeTimeoutError,
  RustBridgeUnavailableError,
} from "./client";

const logger = createCodeBotLogger("rust-catalog");
const METHOD_NOT_FOUND = -32601;
const INVALID_PARAMS = -32602;
const INTERNAL_ERROR = -32603;
const PROBE_RETRY_MS = 30_000;
const OP_REQUEST_TIMEOUT_MS = 150_000;
const PROTON_REQUEST_EXTRA_MS = 30_000;
export const CATALOG_OUTPUT_EVENT = "catalog:password.output";

export function rustCatalogEnabled(env: NodeJS.ProcessEnv = process.env): boolean {
  const value = env.CODEBOT_RUST_CATALOG?.trim().toLowerCase();
  return value === "1" || value === "true" || value === "on";
}

export function resolveCatalogProbeBinary(env: NodeJS.ProcessEnv = process.env): string {
  if (env.CODEBOT_CATALOG_PROBE_BIN) return env.CODEBOT_CATALOG_PROBE_BIN;
  const name = process.platform === "win32" ? "catalog-probe.exe" : "catalog-probe";
  const resources = (process as { resourcesPath?: string }).resourcesPath;
  const candidates = [
    ...(resources ? [join(resources, "bin", name)] : []),
    ...(env.CARGO_TARGET_DIR
      ? [join(env.CARGO_TARGET_DIR, "release", name), join(env.CARGO_TARGET_DIR, "debug", name)]
      : []),
    join(process.cwd(), "target", "release", name),
    join(process.cwd(), "target", "debug", name),
  ];
  return candidates.find((candidate) => existsSync(candidate)) ?? candidates[0] ?? name;
}

export type CatalogRpc = {
  request(method: string, params?: unknown, options?: RequestOptions): Promise<unknown>;
  onEvent?(listener: (event: string, payload: unknown) => void): () => void;
};

export type CatalogCallKind = "read" | "effect";

let sharedRpc: (() => CatalogRpc | undefined) | null = null;
let probe: { client: Promise<RustBridgeClient | undefined>; until: number } | undefined;

export function useRustCatalog(client: CatalogRpc | (() => CatalogRpc | undefined) | null): void {
  sharedRpc = client === null ? null : typeof client === "function" ? client : () => client;
}

function startProbe(env: NodeJS.ProcessEnv): Promise<RustBridgeClient | undefined> {
  if (probe && Date.now() < probe.until) return probe.client;
  const client = (async () => {
    const binary = resolveCatalogProbeBinary(env);
    if (!existsSync(binary)) return undefined;
    const started = new RustBridgeClient({ command: binary, requestTimeoutMs: 120_000 });
    try {
      await started.start();
      return started;
    } catch {
      await started.stop().catch(() => undefined);
      return undefined;
    }
  })();
  const entry = { client, until: Number.POSITIVE_INFINITY };
  probe = entry;
  void client.then((started) => {
    if (!started) entry.until = Date.now() + PROBE_RETRY_MS;
  });
  return client;
}

export async function stopRustCatalog(): Promise<void> {
  const started = probe?.client;
  probe = undefined;
  closeSharedSyncCatalog();
  const client = await started;
  await client?.stop();
}

async function* connections(env: NodeJS.ProcessEnv): AsyncGenerator<CatalogRpc> {
  const shared = sharedRpc?.();
  if (shared) yield shared;
  const own = await startProbe(env);
  if (own && own !== shared) yield own;
}

export function catalogFallsBack(error: unknown, kind: CatalogCallKind = "read"): boolean {
  if (error instanceof RustBridgeUnavailableError || error instanceof RustBridgeBusyError) return true;
  if (error instanceof RustBridgeRpcError)
    return (
      error.code === METHOD_NOT_FOUND ||
      error.code === INVALID_PARAMS ||
      (kind === "read" && error.code === INTERNAL_ERROR)
    );
  return kind === "read" && (error instanceof RustBridgeCrashError || error instanceof RustBridgeTimeoutError);
}

type FallbackListener = (method: string, error: unknown) => void;
let fallbackListener: FallbackListener | null = null;
const reportedFallbacks = new Set<string>();

export function onCatalogFallback(listener: FallbackListener | null): void {
  fallbackListener = listener;
}

function fellBack(method: string, error: unknown): void {
  fallbackListener?.(method, error);
  if (error instanceof RustBridgeUnavailableError || error instanceof RustBridgeBusyError) return;
  const reason =
    error instanceof RustBridgeRpcError ? String(error.code) : error instanceof Error ? error.name : "error";
  const key = `${method} ${reason}`;
  if (reportedFallbacks.has(key)) return;
  reportedFallbacks.add(key);
  logger.warn("The Rust catalog did not answer a call. The TypeScript code answers it.", { method, reason });
}

function domainError(error: unknown): unknown {
  return error instanceof RustBridgeRpcError ? new Error(error.message) : error;
}

export async function rustCatalogAttempt(
  method: string,
  params: unknown,
  kind: CatalogCallKind = "read",
  options: RequestOptions = {},
  env: NodeJS.ProcessEnv = process.env,
): Promise<{ value: unknown } | null> {
  if (!rustCatalogEnabled(env)) return null;
  for await (const rpc of connections(env)) {
    try {
      return { value: await rpc.request(method, params, options) };
    } catch (error) {
      if (!catalogFallsBack(error, kind)) throw domainError(error);
      fellBack(method, error);
    }
  }
  return null;
}

export function rustCatalogRoute<T>(method: string, params: () => unknown): Effect.Effect<{ value: T } | null> {
  if (!rustCatalogEnabled()) return Effect.succeed(null);
  return Effect.promise(
    async (signal) => (await rustCatalogAttempt(method, params(), "read", { signal })) as { value: T } | null,
  );
}

export function rustCatalogSync<T>(
  method: string,
  params: unknown,
  env: NodeJS.ProcessEnv = process.env,
): { value: T } | null {
  if (!rustCatalogEnabled(env)) return null;
  const helper = sharedSyncCatalog(() => resolveCatalogProbeBinary(env));
  if (!helper) return null;
  try {
    return { value: helper.call(method, params) as T };
  } catch (error) {
    if (!catalogFallsBack(error)) throw domainError(error);
    fellBack(method, error);
    return null;
  }
}

export async function rustCatalogReady(timeoutMs = 10_000, env: NodeJS.ProcessEnv = process.env): Promise<boolean> {
  if (!rustCatalogEnabled(env)) return false;
  const helper = sharedSyncCatalog(() => resolveCatalogProbeBinary(env));
  return helper ? helper.ready(timeoutMs) : false;
}

export const toBase64 = (bytes: Uint8Array): string => Buffer.from(bytes).toString("base64");
export const fromBase64 = (text: string): Uint8Array => new Uint8Array(Buffer.from(text, "base64"));

export interface RustSkillArchive {
  files: Array<[string, string]>;
  executable: string[];
}

export function decodeSkillArchive(archive: RustSkillArchive): {
  files: Record<string, Uint8Array>;
  executable: Set<string>;
} {
  const files: Record<string, Uint8Array> = {};
  for (const [name, data] of archive.files) files[name] = fromBase64(data);
  return { files, executable: new Set(archive.executable) };
}

function presentEnv(env: NodeJS.ProcessEnv): Record<string, string> {
  return Object.fromEntries(
    Object.entries(env).filter((entry): entry is [string, string] => typeof entry[1] === "string"),
  );
}

function abortError(signal: AbortSignal): Error {
  return Object.assign(new Error("The operation was aborted", { cause: signal.reason }), {
    name: "AbortError",
    code: "ABORT_ERR",
  });
}

export type RustOpRunResult =
  | { stdout: string }
  | { failure: { kind: "appUnreachable"; stderr: string } | { kind: "cli"; detail: string; forbidden: boolean } };

export function opCallKind(args: readonly string[]): CatalogCallKind {
  return args[0] === "--version" || args[1] === "list" || args[1] === "get" ? "read" : "effect";
}

export async function rustOpRun(
  executable: string,
  args: readonly string[],
  signal: AbortSignal,
  env: NodeJS.ProcessEnv = process.env,
): Promise<RustOpRunResult | null> {
  if (!rustCatalogEnabled(env)) return null;
  for await (const rpc of connections(env)) {
    if (signal.aborted) throw abortError(signal);
    try {
      const value = await rpc.request(
        "catalog:password.opRun",
        { executable, args, env: presentEnv(env) },
        { signal, timeoutMs: OP_REQUEST_TIMEOUT_MS },
      );
      return value as RustOpRunResult;
    } catch (error) {
      if (signal.aborted) throw abortError(signal);
      if (!catalogFallsBack(error, opCallKind(args))) throw domainError(error);
      fellBack("catalog:password.opRun", error);
    }
  }
  return null;
}

export interface RustProtonRunResult {
  code: number | null;
  stdout: string;
  stderr: string;
}

export async function rustProtonRun(
  executable: string,
  args: readonly string[],
  options: { env: Record<string, string>; signal: AbortSignal; timeoutMs: number; onOutput?: (text: string) => void },
  env: NodeJS.ProcessEnv = process.env,
): Promise<RustProtonRunResult | null> {
  if (!rustCatalogEnabled(env)) return null;
  for await (const rpc of connections(env)) {
    if (options.onOutput && !rpc.onEvent) continue;
    const stream = options.onOutput
      ? `proton-${process.pid}-${Date.now()}-${Math.random().toString(16).slice(2)}`
      : null;
    const stop =
      stream === null
        ? undefined
        : rpc.onEvent?.((event, payload) => {
            const output = payload as { stream?: unknown; text?: unknown };
            if (event === CATALOG_OUTPUT_EVENT && output.stream === stream && typeof output.text === "string")
              options.onOutput?.(output.text);
          });
    try {
      const value = await rpc.request(
        "catalog:password.protonRun",
        {
          executable,
          args,
          env: options.env,
          parentEnv: presentEnv(env),
          timeoutMs: options.timeoutMs,
          ...(stream === null ? {} : { stream }),
        },
        { signal: options.signal, timeoutMs: options.timeoutMs + PROTON_REQUEST_EXTRA_MS },
      );
      return value as RustProtonRunResult;
    } catch (error) {
      if (options.signal.aborted || !catalogFallsBack(error, "effect")) throw domainError(error);
      fellBack("catalog:password.protonRun", error);
    } finally {
      stop?.();
    }
  }
  return null;
}

export function catalogApi(client: CatalogRpc) {
  const call = <T>(method: string, params: unknown) => client.request(method, params) as Promise<T>;
  return {
    skillFrontmatter: (text: string, slug: string) =>
      call<{ description?: string; problem?: string }>("catalog:skills.frontmatter", { text, slug }),
    inspectSkillMarkdown: (markdown: string) =>
      call<{ name: string; description: string; slug: string; files: string[] }>("catalog:skills.inspectMarkdown", {
        markdown,
      }),
    inspectSkillArchive: (bytes: Uint8Array) =>
      call<{ name: string; description: string; slug: string; files: string[] }>("catalog:skills.inspectArchive", {
        base64: toBase64(bytes),
      }),
    readSkillArchive: async (bytes: Uint8Array) =>
      decodeSkillArchive(await call<RustSkillArchive>("catalog:skills.readArchive", { base64: toBase64(bytes) })),
    isUnsafeArchivePath: (name: string) => call<boolean>("catalog:skills.unsafePath", { name }),
    listHomeSkills: (home: string) =>
      call<Array<{ slug: string; description: string; directory: string; file: string }>>("catalog:skills.listHome", {
        home,
      }),
    providers: () =>
      call<{ providers: Array<{ id: string; cliName: string; skillFolders: string[] }>; workspaceFolders: string[] }>(
        "catalog:skills.providers",
        {},
      ),
    normalizeMemorySite: (value: string) => call<string | null>("catalog:memory.normalizeSite", { value }),
    memorySitesForHost: (value: string) => call<string[]>("catalog:memory.sitesForHost", { value }),
    websiteMatchesOrigin: (website: { url: string; autofill: "anywhere" | "exact" | "never" }, origin: string) =>
      call<boolean>("catalog:password.websiteMatches", { website, origin }),
    allowedSignInPage: (url: string | null, hosts: readonly string[]) =>
      call<string | null>("catalog:password.signInPage", { url, hosts }),
    opRun: (executable: string, args: readonly string[], signal?: AbortSignal) =>
      client.request(
        "catalog:password.opRun",
        { executable, args },
        { timeoutMs: OP_REQUEST_TIMEOUT_MS, ...(signal ? { signal } : {}) },
      ) as Promise<RustOpRunResult>,
  };
}
