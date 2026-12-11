// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: JSON from the Rust host and the platform has no static type; the endpoint decoders check the shape.
// biome-ignore-all lint/plugin: generic JSON carrier of the Rust bridge; callers decode the payload.
import { type ChildProcessWithoutNullStreams, spawn, spawnSync } from "node:child_process";
import { existsSync } from "node:fs";
import { join } from "node:path";
import { onJsonLines } from "./json-lines";

/** Off by default. Set CODEBOT_RUST_REMOTE=1 to route Computer Use and remote desktop launching to `codebot-remote-host`. */
export function rustRemoteEnabled(env: NodeJS.ProcessEnv = process.env): boolean {
  const value = env.CODEBOT_RUST_REMOTE?.trim().toLowerCase();
  return value === "1" || value === "true" || value === "on";
}

export function resolveRemoteHostBinary(env: NodeJS.ProcessEnv = process.env): string {
  if (env.CODEBOT_REMOTE_HOST_BIN) return env.CODEBOT_REMOTE_HOST_BIN;
  const name = process.platform === "win32" ? "codebot-remote-host.exe" : "codebot-remote-host";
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

export type RemoteMacPermissionId = "screen-recording" | "accessibility";

/** Same JSON as `ComputerUseState` in packages/contracts/src/ipc-app-auth.ts (message is a source-text key; TS renders it). */
export interface RemoteComputerUseState {
  status: "unsupported" | "driver-missing" | "permissions-required" | "restart-required" | "ready" | "error";
  permissions: { id: RemoteMacPermissionId; granted: boolean }[];
  message: string | null;
  /** Values for the `{placeholders}` of `message` (for example `reason`). */
  messageArgs?: Record<string, string>;
}

export type CuaEndpoint = { kind: "unix-socket"; directory: string } | { kind: "windows-pipe"; name: string };

export interface RemoteRuntimePaths {
  sunshine: string;
  moonlightWebServer: string;
  moonlightStreamer: string;
}

export interface RemoteStartParams {
  paths: RemoteRuntimePaths;
  stateDir: string;
  platform: "darwin" | "win32" | "linux";
  username: string;
  password: string;
  header: string;
  pairingName: string;
  iceToken: string;
  iceEndpoint: string;
  selectedDisplayId?: string | null;
  env?: Record<string, string>;
  /** The 7-day software-encoder marker is active (Windows). */
  softwareEncoder?: boolean;
}

export interface RemoteRunning {
  sunshineBasePort: number;
  moonlightPort: number;
  webrtc: { min: number; max: number };
}

export interface RemoteMcpServer {
  id: string;
  name: string;
  transport: "stdio";
  enabled: boolean;
  command: string;
  args: string[];
  env: { key: string; value: string }[];
  envPassthrough: string[];
  workingDirectory: string;
  url: string;
  headers: { key: string; value: string }[];
}

export type RemoteProcessEvent =
  | { kind: "output"; name: "sunshine" | "moonlight"; line: string }
  | { kind: "exited"; name: "sunshine" | "moonlight"; code: number | null }
  | { kind: "cuaState"; state: RemoteComputerUseState }
  | { kind: "cuaMcpServer"; server: RemoteMcpServer | null }
  | { kind: "cuaDiagnostic"; line: string }
  | { kind: "cuaRunning"; running: boolean; mcpConfig: RemoteMcpServer | null }
  | { kind: "cuaToolCall" }
  | { kind: "cuaAction"; action: RemoteObservedAction | null }
  | { kind: "cuaPointer"; pointer: RemoteObservedPointer | null };

/** Same shapes as `ObservedAction` / `ObservedPointer` in cua-driver-action-tap.ts (`at` is epoch milliseconds). */
export interface RemoteObservedAction {
  tool: string;
  pid: number | null;
  windowId: number | null;
  at: number;
}
export interface RemoteObservedPointer {
  tool: string;
  windowId: number | null;
  screenshotWidth: number | null;
  x: number;
  y: number;
  at: number;
}

export interface RemoteSuperviseParams {
  executable: string | null;
  commandAlias?: string | null;
  endpoint: CuaEndpoint;
  supported: boolean;
  hostBundleId: string;
  platform: "darwin" | "win32" | "linux";
  /** Agent display environment added to the parent environment of the driver. */
  env?: Record<string, string>;
  /** Linux without a separate agent display: the tap forces `delivery_mode: foreground` (TS `computerUseForegroundInput`). */
  foregroundInput?: boolean;
}

export interface RemoteCuaSnapshot {
  state: RemoteComputerUseState;
  running: boolean;
  /** The server providers should use (only while the state is `ready`). */
  mcpServer: RemoteMcpServer | null;
  /** The server whenever the driver runs (TS `mcpServerConfig`). */
  mcpConfig?: RemoteMcpServer | null;
  missingPermissions?: RemoteMacPermissionId[];
  waylandInputRefused?: boolean;
  /** Where providers connect: the tap when it listens, else the driver socket. */
  tapAddress?: string | null;
}

export interface RemoteSunshineSetup {
  hostName: string;
  username: string;
  screenRecording: "allowed" | "blocked";
  accessibility: "allowed" | "blocked";
  guiSession: "allowed" | "blocked";
  displays: "allowed" | "unavailable" | "failed";
  restartRequired: boolean;
}

export interface RemoteLocalDisplay {
  id: string;
  label: string;
  width: number;
  height: number;
  primary: boolean;
  origin?: [number, number] | null;
}

class RemoteHostError extends Error {
  constructor(
    readonly code: string,
    message: string,
  ) {
    super(message);
  }
}

interface Reply {
  id: number;
  ok: boolean;
  result?: unknown;
  error?: { code: string; message: string };
}

/** One long-lived `codebot-remote-host` child speaking line JSON. Methods are listed in crates/remote/src/host.rs. */
export class RustRemoteHost {
  readonly #child: ChildProcessWithoutNullStreams;
  readonly #pending = new Map<number, { resolve: (value: unknown) => void; reject: (error: Error) => void }>();
  readonly #listeners: ((event: RemoteProcessEvent) => void)[] = [];
  #next = 1;
  #alive = true;

  constructor(binary = resolveRemoteHostBinary()) {
    this.#child = spawn(binary, [], { stdio: ["pipe", "pipe", "pipe"], windowsHide: true });
    this.#child.stdin.on("error", () => {});
    this.#child.stderr.on("data", () => {});
    // Not node:readline: it also ends a line at U+2028/U+2029, which serde_json writes raw (a window title, a path).
    onJsonLines(this.#child.stdout, (line) => {
      let message: Reply & { event?: string; payload?: RemoteProcessEvent };
      try {
        message = JSON.parse(line);
      } catch {
        return;
      }
      if (message.event === "remote" && message.payload) {
        for (const listener of this.#listeners) listener(message.payload);
        return;
      }
      const waiter = this.#pending.get(message.id);
      if (!waiter) return;
      this.#pending.delete(message.id);
      if (message.ok) waiter.resolve(message.result);
      else waiter.reject(new RemoteHostError(message.error?.code ?? "INTERNAL", message.error?.message ?? "failed"));
    });
    this.#child.once("exit", () => {
      this.#alive = false;
      for (const waiter of this.#pending.values())
        waiter.reject(new RemoteHostError("EXITED", "codebot-remote-host exited"));
      this.#pending.clear();
    });
  }

  /** False after the child exited (the shared host is then replaced on next use). */
  get alive(): boolean {
    return this.#alive;
  }

  call<T = unknown>(method: string, params: Record<string, unknown> = {}): Promise<T> {
    const id = this.#next++;
    return new Promise<T>((resolve, reject) => {
      this.#pending.set(id, { resolve: resolve as (value: unknown) => void, reject });
      this.#child.stdin.write(`${JSON.stringify({ id, method, params })}\n`);
    });
  }

  onProcessEvent(listener: (event: RemoteProcessEvent) => void): void {
    this.#listeners.push(listener);
  }

  /** Closing stdin makes the host stop the runtime and the driver connection, then exit. */
  close(): void {
    this.#child.stdin.end();
  }

  // Computer Use (cua-driver).
  resolveDriver(input: Record<string, unknown>): Promise<{ path: string | null }> {
    return this.call("cua.resolveDriver", input);
  }
  endpoint(input: {
    platform: string;
    userDataPath: string;
    temporaryDirectory: string;
    runtimeDirectory?: string | null;
  }): Promise<{ endpoint: CuaEndpoint; socketPath: string; tapPath: string }> {
    return this.call("cua.endpoint", input);
  }
  serveSpec(
    input: Record<string, unknown>,
  ): Promise<{ args: string[]; env: Record<string, string>; maxSocketPathLength: number | null }> {
    return this.call("cua.serveSpec", input);
  }
  /** No `permissions`: initial state. With `permissions` (the daemon's answer): the next state. */
  permissionState(
    input: Record<string, unknown>,
  ): Promise<{ state: RemoteComputerUseState; missing: RemoteMacPermissionId[] }> {
    return this.call("cua.permissionState", input);
  }
  cuaConnect(socketPath: string): Promise<null> {
    return this.call("cua.connect", { socketPath });
  }
  listWindows(): Promise<unknown> {
    return this.call("cua.listWindows");
  }
  sessions(): Promise<unknown> {
    return this.call("cua.sessions");
  }
  cuaClose(): Promise<null> {
    return this.call("cua.close");
  }

  // Driver supervision (CuaDriverRuntime): state, MCP server and diagnostics arrive as `cua*` process events.
  supervise(params: RemoteSuperviseParams): Promise<RemoteCuaSnapshot> {
    return this.call("cua.supervise", params as unknown as Record<string, unknown>);
  }
  cuaState(): Promise<{ state: RemoteComputerUseState }> {
    return this.call("cua.state");
  }
  cuaWarmUp(): Promise<RemoteCuaSnapshot> {
    return this.call("cua.warmUp");
  }
  cuaStart(): Promise<RemoteCuaSnapshot> {
    return this.call("cua.start");
  }
  cuaStopDriver(): Promise<null> {
    return this.call("cua.stopDriver");
  }
  cuaRequireRestart(): Promise<null> {
    return this.call("cua.requireRestart");
  }
  cuaSnapshot(): Promise<RemoteCuaSnapshot> {
    return this.call("cua.snapshot");
  }

  // Remote desktop (Sunshine + Moonlight Web).
  passwordHash(password: string, salt: string): Promise<{ hash: string }> {
    return this.call("remote.passwordHash", { password, salt });
  }
  resolveRuntime(input: {
    rootBase: string;
    platform: string;
    architecture: string;
    overrideRoot?: string;
  }): Promise<{ paths: RemoteRuntimePaths | null }> {
    return this.call("remote.resolveRuntime", input);
  }
  checkLock(input: {
    lockJson: string;
    target: string;
    root: string;
    archive?: string;
  }): Promise<{ recipeVersion: number; problems: unknown[] }> {
    return this.call("remote.checkLock", input);
  }
  start(params: RemoteStartParams): Promise<RemoteRunning> {
    return this.call("remote.start", params as unknown as Record<string, unknown>);
  }
  stop(): Promise<null> {
    return this.call("remote.stop");
  }

  /** Restart Sunshine on another display while the runtime runs (TS `selectDisplay`). */
  restartSunshine(displayId: string): Promise<null> {
    return this.call("remote.restartSunshine", { displayId });
  }
  flags(): Promise<{ screenCaptureDenied: boolean; windowsCaptureDenied: boolean }> {
    return this.call("remote.flags");
  }
  /** Tap state: the last action / pointer the tap saw (null when none or older than `maxAgeMs`). */
  lastAction(maxAgeMs: number): Promise<RemoteObservedAction | null> {
    return this.call("cua.lastAction", { maxAgeMs });
  }
  lastPointer(maxAgeMs: number): Promise<RemoteObservedPointer | null> {
    return this.call("cua.lastPointer", { maxAgeMs });
  }

  // Sunshine REST and Moonlight pairing, after `start` (credentials and ports stay inside the host).
  setup(): Promise<RemoteSunshineSetup> {
    return this.call("remote.setup");
  }
  test(
    action: "start" | "status" | "stop",
  ): Promise<{ active: boolean; mouse: boolean; keyboard: boolean; code: string }> {
    return this.call("remote.test", { action });
  }
  displays(local: RemoteLocalDisplay[]): Promise<{ displays: Omit<RemoteLocalDisplay, "origin">[] }> {
    return this.call("remote.displays", { local });
  }
  switchDisplay(displayId: string): Promise<null> {
    return this.call("remote.switchDisplay", { displayId });
  }
  /** Moonlight Web: one paired local host per streamer slot, then the Desktop app. Pairing progress arrives as `moonlight` output lines. */
  bootstrap(): Promise<{ hostId: number; hostIds: number[]; desktopAppId: number }> {
    return this.call("remote.bootstrap");
  }
}

let sharedHost: RustRemoteHost | null = null;

/** One `codebot-remote-host` for the whole process: Computer Use and the remote desktop share it. Replaced if it died. */
export function sharedRemoteHost(): RustRemoteHost {
  if (!sharedHost || !sharedHost.alive) sharedHost = new RustRemoteHost();
  return sharedHost;
}

/** Test and shutdown hook: close the shared host. */
export function closeSharedRemoteHost(): void {
  sharedHost?.close();
  sharedHost = null;
}

/**
 * Synchronous Windows short path through `codebot-remote-host --short-path <path>` (the TS caller is synchronous, so it
 * cannot use the line-JSON host). `null` means the host could not answer: the caller then uses its own code.
 */
export function rustShortPath(path: string, binary = resolveRemoteHostBinary()): string | null {
  try {
    const result = spawnSync(binary, ["--short-path", path], { encoding: "utf8", timeout: 5_000, windowsHide: true });
    if (result.error || result.status !== 0 || typeof result.stdout !== "string") return null;
    return result.stdout;
  } catch {
    return null;
  }
}
