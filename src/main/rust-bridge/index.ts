// Starts and stops the Rust sidecar and routes endpoint groups to it. Off unless CODEBOT_RUST_CORE is set.
//
// Wiring (one call site each, done by the app entry, not here):
//   const bridge = await startRustBridge();            // returns undefined when the flag is off
//   registerIpcGroup("explorer", routeGroupToRust("explorer", handlers));
//   attachRustBridgeToApp(app);                        // stops the sidecar before quit
import { existsSync } from "node:fs";
import { join } from "node:path";
import { IPC_ENDPOINTS, type IpcEndpointGroup } from "@codebot/contracts/ipc";
import { handleTrusted } from "../trusted-ipc";
import { RustBridgeClient, type RustBridgeLogger, RustBridgeUnavailableError } from "./client";
import { type RustBridgeFlags, readRustBridgeFlags } from "./flags";

export { RustBridgeClient } from "./client";
export { readRustBridgeFlags } from "./flags";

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
  if (env.CARGO_TARGET_DIR) candidates.push(join(env.CARGO_TARGET_DIR, "debug", file), join(env.CARGO_TARGET_DIR, "release", file));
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
  const client = options.createClient ? options.createClient(command) : new RustBridgeClient({ command, logger: options.logger });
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

export async function stopRustBridge(): Promise<void> {
  const client = active;
  active = undefined;
  activeFlags = undefined;
  await client?.stop();
}

/** True when `group` is routed to Rust now. */
export function isGroupRoutedToRust(group: string): boolean {
  return active !== undefined && (activeFlags?.groups.includes(group) ?? false);
}

/**
 * Replace the request handlers of `group` with calls to the sidecar, when the group is routed.
 * Each call still goes through `handleTrusted`, so the sender check stays. When the sidecar is not
 * ready at call time the call fails with RustBridgeUnavailableError (a TypeScript fallback is a next step:
 * BoundHandler registers on ipcMain directly, so it cannot be called from here). Rust must validate payloads itself,
 * because the TypeScript decoders are not used for routed endpoints.
 * Groups whose handlers use a custom `authorizedHandler` should not be routed until Rust repeats that check.
 */
export function routeGroupToRust<Handlers extends Readonly<Record<string, unknown>>>(group: string, handlers: Handlers): Handlers {
  if (!isGroupRoutedToRust(group)) return handlers;
  const groups: Readonly<Record<string, IpcEndpointGroup | undefined>> = IPC_ENDPOINTS;
  const endpoints = groups[group];
  if (!endpoints) throw new Error(`The IPC group ${group} does not exist.`);
  const routed: Record<string, unknown> = { ...handlers };
  for (const [name, endpoint] of Object.entries(endpoints)) {
    if (endpoint.kind !== "request") continue;
    const channel = endpoint.channel;
    routed[name] = (registeredChannel: string) => {
      handleTrusted(
        registeredChannel,
        (payload: unknown) => payload,
        async (payload) => {
          const client = active;
          if (client?.status !== "ready") {
            throw new RustBridgeUnavailableError(`The Rust sidecar is not ready for ${channel}.`);
          }
          return client.request(channel, payload);
        },
      );
    };
  }
  return routed as Handlers;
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
