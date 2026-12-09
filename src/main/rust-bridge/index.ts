// Starts and stops the Rust sidecar and routes endpoint groups to it. Off unless CODEBOT_RUST_CORE is set.
//
// Wiring in src/main/index.ts:
//   void startRustBridge({ logger })                   // after the main window opens; does nothing when the flag is off
//   registerIpcGroups(routeGroupsToRust({ ... }))      // groups named in CODEBOT_RUST_GROUPS go to Rust, with TS fallback
//   explorer: routeExplorerToRust(explorer, agents)    // the explorer group routes inside its service (see below)
//   await stopRustBridge()                             // in prepareForShutdown (attachRustBridgeToApp is an alternative)
import { existsSync } from "node:fs";
import { join } from "node:path";
import { query as claudeSdkQuery } from "@anthropic-ai/claude-agent-sdk";
import { IPC_ENDPOINTS, type IpcEndpointGroup } from "@codebot/contracts/ipc";
import { type IpcMainInvokeEvent, ipcMain } from "electron";
import type { ClaudeAgentClient } from "../../backend/claude-client";
import { agentLaunchPath } from "../../backend/cli";
import { runCauseEffect } from "../../backend/effect-boundary";
import { type ExplorerAgentSource, explorerScopeFolders } from "../explorer/explorer-roots";
import type { ExplorerService } from "../explorer/explorer-service";
import { handlerGuards } from "../ipc/define-ipc-group";
import { isTrustedRendererUrl } from "../trusted-renderer";
import { stopRustBrowserSignals } from "./browser-signals";
import {
  type RustClaudeQueryParams,
  resolveClaudeHostBinary,
  rustClaudeEnabled,
  rustClaudeQueryFactory,
} from "./claude";
import { RustBridgeClient, type RustBridgeLogger, RustBridgeRpcError, RustBridgeUnavailableError } from "./client";
import { type RustBridgeFlags, readRustBridgeFlags } from "./flags";
import { shutdownSharedProviderHost } from "./providers";
import { closeSharedRemoteHost } from "./remote";
import { createRustRuntime, type RustRuntime, rustRuntimeEnabled } from "./runtime";
import { withRustExplorer } from "./workspace";

export { RustBridgeClient } from "./client";
export { readRustBridgeFlags } from "./flags";

const METHOD_NOT_FOUND = -32601;

let active: RustBridgeClient | undefined;
let activeFlags: RustBridgeFlags | undefined;

export function getRustBridge(): RustBridgeClient | undefined {
  return active;
}

export interface LocateOptions {
  readonly resourcesPath?: string;
  readonly cwd?: string;
  readonly platform?: NodeJS.Platform;
  readonly env?: Readonly<Record<string, string | undefined>>;
  readonly exists?: (path: string) => boolean;
}

/** Binary lookup: override flag, packaged resources, then a cargo target folder (dev). */
export function locateCoreBinary(flags: RustBridgeFlags, options: LocateOptions = {}): string | undefined {
  if (flags.binaryOverride) return flags.binaryOverride;
  const platform = options.platform ?? process.platform;
  const exists = options.exists ?? existsSync;
  const file = platform === "win32" ? "codebot-core.exe" : "codebot-core";
  const env = options.env ?? process.env;
  const candidates: string[] = [];
  if (options.resourcesPath) candidates.push(join(options.resourcesPath, "bin", file));
  if (env.CARGO_TARGET_DIR)
    candidates.push(join(env.CARGO_TARGET_DIR, "debug", file), join(env.CARGO_TARGET_DIR, "release", file));
  const cwd = options.cwd ?? process.cwd();
  candidates.push(join(cwd, "target", "debug", file), join(cwd, "target", "release", file));
  return candidates.find((candidate) => exists(candidate));
}

export interface StartOptions extends LocateOptions {
  readonly logger?: RustBridgeLogger;
  readonly createClient?: (command: string) => RustBridgeClient;
}

/** Start the sidecar when the flag is on. Returns undefined (and does nothing) when it is off or the binary is missing. */
export async function startRustBridge(options: StartOptions = {}): Promise<RustBridgeClient | undefined> {
  const flags = readRustBridgeFlags(options.env);
  if (!flags.enabled) return undefined;
  if (active) return active;
  const command = locateCoreBinary(flags, { resourcesPath: process.resourcesPath, ...options });
  if (!command) {
    options.logger?.warn("CODEBOT_RUST_CORE is on, but no codebot-core binary was found. Rust routing is off.");
    return undefined;
  }
  const client = options.createClient
    ? options.createClient(command)
    : new RustBridgeClient({ command, logger: options.logger });
  active = client;
  activeFlags = flags;
  try {
    await client.start();
  } catch (error) {
    options.logger?.error(`The Rust sidecar did not start: ${error instanceof Error ? error.message : String(error)}`);
    await client.stop();
    active = undefined;
    activeFlags = undefined;
    return undefined;
  }
  return client;
}

/** How long app exit waits for the Rust helpers. A helper that does not stop in time is left to die with the app's pipes. */
export const RUST_STOP_TIMEOUT_MS = 3_000;

/** Wait for `work`, but at most `ms`. Never rejects; a late failure is ignored. */
export async function stopWithin(
  work: () => Promise<unknown> | undefined,
  ms: number = RUST_STOP_TIMEOUT_MS,
): Promise<void> {
  let timer: ReturnType<typeof setTimeout> | undefined;
  const limit = new Promise<void>((done) => {
    timer = setTimeout(done, ms);
    timer.unref?.();
  });
  try {
    await Promise.race([
      Promise.resolve()
        .then(work)
        .catch(() => undefined),
      limit,
    ]);
  } finally {
    clearTimeout(timer);
  }
}

/**
 * Stops every Rust helper the app may have started: the sidecar, the Claude host, the shared provider host
 * (`shutdownSharedProviderHost`, so the helper and its CLIs exit and scripts using it can end) and the shared remote host.
 * Safe when nothing was started or the flags are off. Each stop is bounded by `RUST_STOP_TIMEOUT_MS`, so quit is never
 * held up for long. Called from `prepareForShutdown` in src/main/index.ts.
 */
export async function stopRustBridge(): Promise<void> {
  const client = active;
  active = undefined;
  activeFlags = undefined;
  runtimeDecision = undefined;
  const claude = claudeHost;
  claudeHost = undefined;
  claudeFactory = undefined;
  await Promise.all([
    stopWithin(() => client?.stop()),
    stopWithin(() => claude?.stop()),
    stopWithin(() => shutdownSharedProviderHost()),
    stopWithin(async () => closeSharedRemoteHost()),
    stopWithin(async () => stopRustBrowserSignals()),
  ]);
}

let runtimeDecision: Promise<RustRuntime | null> | undefined;

/**
 * The Rust agent runtime for `AgentService` (`rustRuntime` option), or null (the TypeScript classes run). Decided once
 * per session: CODEBOT_RUST_RUNTIME on, the sidecar (CODEBOT_RUST_CORE) started and ready. The sidecar is started here
 * (not later in main) because the service needs the answer when it is built; `startRustBridge` is idempotent.
 */
export function rustRuntimeForApp(options: StartOptions = {}): Promise<RustRuntime | null> {
  const env = options.env ?? process.env;
  if (!rustRuntimeEnabled(env)) return Promise.resolve(null);
  runtimeDecision ??= startRustBridge(options).then((client) => createRustRuntime(client, env));
  return runtimeDecision;
}

let claudeHost: RustBridgeClient | undefined;
let claudeFactory: ConstructorParameters<typeof ClaudeAgentClient>[1] | undefined;

/**
 * Query factory for `ClaudeAgentClient`: the Rust `claude-host` when CODEBOT_RUST_CLAUDE is on, else undefined (the app
 * keeps the SDK `query`). One host for the whole app. Queries the host cannot run (containers, launchers, Windows)
 * go to the SDK. Stopped by `stopRustBridge`.
 */
export function rustClaudeQuery(
  env: NodeJS.ProcessEnv = process.env,
): ConstructorParameters<typeof ClaudeAgentClient>[1] {
  if (!rustClaudeEnabled(env)) return undefined;
  if (claudeFactory) return claudeFactory;
  const host = new RustBridgeClient({ command: resolveClaudeHostBinary(env), env, requestTimeoutMs: 120_000 });
  const factory = rustClaudeQueryFactory(
    env,
    {
      // `hostSpawnable` is only for the adapter; the SDK should not see it.
      fallback: (params: RustClaudeQueryParams) => {
        // biome-ignore lint/nursery/noUnsafeTypeAssertion: the adapter's loose option bag goes to the SDK unchanged, minus `hostSpawnable`.
        // biome-ignore lint/plugin: same bag; the SDK validates its own options.
        const { hostSpawnable: _ignored, ...options } = (params.options ?? {}) as Record<string, unknown>;
        // biome-ignore lint/nursery/noUnsafeTypeAssertion: the adapter's query types are looser than the SDK's.
        return claudeSdkQuery({ ...params, options } as never) as never;
      },
    },
    host,
  );
  if (!factory) return undefined;
  claudeHost = host;
  // The adapter's query types are looser than the SDK's; it implements the `ClaudeQuery` the runtime uses.
  // biome-ignore lint/nursery/noUnsafeTypeAssertion: see the comment above.
  claudeFactory = factory as never;
  return claudeFactory;
}

/** True when `group` is named in CODEBOT_RUST_GROUPS (and CODEBOT_RUST_CORE is on). The sidecar may still be starting. */
export function isGroupRoutedToRust(
  group: string,
  flags: RustBridgeFlags = activeFlags ?? readRustBridgeFlags(),
): boolean {
  return flags.enabled && flags.groups.includes(group);
}

/** Groups whose Rust endpoints take extra params, so they are routed by a service wrapper, not by channel. */
const SERVICE_ROUTED_GROUPS: ReadonlySet<string> = new Set(["explorer"]);

type IpcListener = (event: IpcMainInvokeEvent, payload: unknown) => unknown;

/** Run `register` (which calls ipcMain.handle once) and return the listener it registered, without registering it. */
function captureListener(channel: string, register: (channel: string) => void): IpcListener {
  const original = ipcMain.handle.bind(ipcMain);
  let captured: IpcListener | undefined;
  ipcMain.handle = ((registeredChannel: string, listener: IpcListener) => {
    if (registeredChannel === channel) captured = listener;
    else original(registeredChannel, listener);
    // biome-ignore lint/nursery/noUnsafeTypeAssertion: The value comes from an untyped boundary (JSON line, Electron IPC); the shape is checked by the surrounding code.
  }) as typeof ipcMain.handle;
  try {
    register(channel);
  } finally {
    // biome-ignore lint/nursery/noUnsafeTypeAssertion: The value comes from an untyped boundary (JSON line, Electron IPC); the shape is checked by the surrounding code.
    ipcMain.handle = original as typeof ipcMain.handle;
  }
  if (!captured) throw new Error(`The handler for ${channel} did not register a listener.`);
  return captured;
}

/** True when the call may run in TypeScript instead: Rust is not ready, or Rust has no such endpoint yet. */
export function shouldFallBackToTypeScript(error: unknown): boolean {
  if (error instanceof RustBridgeUnavailableError) return true;
  return error instanceof RustBridgeRpcError && error.code === METHOD_NOT_FOUND;
}

/**
 * Route the request handlers of `group` to the sidecar when the flags name the group.
 * Per call: (1) the sender check of `handleTrusted`, (2) the handler's own `authorizedHandler` check and payload decoder
 * (taken from `handlerGuards`, so security does not regress), (3) the sidecar. When the sidecar is not ready, or answers
 * "no such endpoint", the original TypeScript handler runs instead (it repeats its own checks). Other Rust errors go to the caller.
 * When the group is not routed, `handlers` is returned unchanged.
 */
// biome-ignore lint/plugin: Free-form JSON carrier of the IPC bridge; the concrete shapes are checked by the endpoint decoders.
export function routeGroupToRust<Handlers extends Readonly<Record<string, unknown>>>(
  group: string,
  handlers: Handlers,
): Handlers {
  if (!isGroupRoutedToRust(group)) return handlers;
  // These groups route inside their service (the Rust endpoints need more than the renderer payload).
  if (SERVICE_ROUTED_GROUPS.has(group)) return handlers;
  const groups: Readonly<Record<string, IpcEndpointGroup | undefined>> = IPC_ENDPOINTS;
  const endpoints = groups[group];
  if (!endpoints) throw new Error(`The IPC group ${group} does not exist.`);
  // biome-ignore lint/plugin: Free-form JSON carrier of the IPC bridge; the concrete shapes are checked by the endpoint decoders.
  const routed: Record<string, unknown> = { ...handlers };
  for (const [name, endpoint] of Object.entries(endpoints)) {
    if (endpoint.kind !== "request") continue;
    const original = handlers[name];
    if (typeof original !== "function") continue;
    const guards = handlerGuards(original);
    routed[name] = (channel: string) => {
      // biome-ignore lint/nursery/noUnsafeTypeAssertion: The value comes from an untyped boundary (JSON line, Electron IPC); the shape is checked by the surrounding code.
      const typescript = captureListener(channel, original as (channel: string) => void);
      ipcMain.handle(channel, async (event: IpcMainInvokeEvent, payload: unknown) => {
        const client = active;
        if (client?.status !== "ready") return typescript(event, payload);
        if (!isTrustedRendererUrl(event.senderFrame?.url))
          throw new Error("Rejected IPC request from an untrusted renderer.");
        guards?.authorize?.(event);
        guards?.decode?.(payload);
        try {
          return await client.request(channel, payload);
        } catch (error) {
          if (shouldFallBackToTypeScript(error)) return typescript(event, payload);
          throw error;
        }
      });
    };
  }
  // biome-ignore lint/nursery/noUnsafeTypeAssertion: The value comes from an untyped boundary (JSON line, Electron IPC); the shape is checked by the surrounding code.
  return routed as Handlers;
}

/** `routeGroupToRust` for every group of an object that is passed to `registerIpcGroups`. Groups the flags do not name stay as they are. */
// biome-ignore lint/plugin: Free-form JSON carrier of the IPC bridge; the concrete shapes are checked by the endpoint decoders.
export function routeGroupsToRust<Groups extends Readonly<Record<string, Readonly<Record<string, unknown>>>>>(
  groups: Groups,
): Groups {
  // biome-ignore lint/plugin: Free-form JSON carrier of the IPC bridge; the concrete shapes are checked by the endpoint decoders.
  const routed: Record<string, unknown> = {};
  for (const [name, handlers] of Object.entries(groups)) routed[name] = routeGroupToRust(name, handlers);
  // biome-ignore lint/nursery/noUnsafeTypeAssertion: The value comes from an untyped boundary (JSON line, Electron IPC); the shape is checked by the surrounding code.
  return routed as Groups;
}

export interface QuitHooks {
  once(event: "before-quit", listener: (event: { preventDefault(): void }) => void): unknown;
}

/** Stop the sidecar before the app quits. Delays quit once, until the sidecar has stopped. */
export function attachRustBridgeToApp(app: QuitHooks, quit: () => void = () => {}): void {
  app.once("before-quit", (event) => {
    if (!active) return;
    event.preventDefault();
    void stopRustBridge().finally(quit);
  });
}

/**
 * The explorer group in Rust: when CODEBOT_RUST_GROUPS names `explorer`, the local file, git and watch calls of the
 * explorer service go to the sidecar (with the agent's folders and git PATH added). The IPC handler keeps its sender
 * check, payload decoder and remote-server routing. Without the flag the service is returned unchanged.
 */
export function routeExplorerToRust(explorer: ExplorerService, agents: ExplorerAgentSource): ExplorerService {
  if (!isGroupRoutedToRust("explorer")) return explorer;
  return withRustExplorer(
    explorer,
    () => (active?.status === "ready" && isGroupRoutedToRust("explorer") ? active : undefined),
    {
      folders: (scope) => explorerScopeFolders(scope, agents),
      gitSearchPath: () => runCauseEffect(agentLaunchPath()),
    },
  );
}
