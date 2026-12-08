import type {
  RemoteComputerUseState,
  RemoteCuaSnapshot,
  RemoteMacPermissionId,
  RemoteMcpServer,
  RemoteObservedAction,
  RemoteObservedPointer,
  RemoteSuperviseParams,
  RustRemoteHost,
} from "./remote";

/** The part of `RustRemoteHost` Computer Use supervision uses (tests pass a fake). */
export type RemoteCuaHost = Pick<
  RustRemoteHost,
  | "supervise"
  | "cuaState"
  | "cuaWarmUp"
  | "cuaStart"
  | "cuaStopDriver"
  | "cuaRequireRestart"
  | "cuaSnapshot"
  | "onProcessEvent"
>;

export interface RemoteCuaBridgeOptions {
  /** Called for every operation: the shared host may have been replaced after a crash. */
  host: () => RemoteCuaHost;
  /** Everything of `cua.supervise` except the executable (found later by the caller). */
  params: () => Omit<RemoteSuperviseParams, "executable">;
  onState: (state: RemoteComputerUseState) => void;
  /** The driver started or ended, or its MCP server config changed: the caller re-announces the MCP server. */
  onRunning: () => void;
  onDiagnostic?: ((message: string) => void) | undefined;
  onToolCall?: (() => void) | undefined;
}

/**
 * Computer Use driver supervision by `codebot-remote-host`, as a cache the synchronous parts of `CuaDriverRuntime` can read:
 * the host pushes state, running and tap observations as events; the operations return a fresh snapshot.
 */
export class RemoteCuaBridge {
  readonly #options: RemoteCuaBridgeOptions;
  readonly #hooked = new WeakSet<object>();
  #supervised: { host: RemoteCuaHost; executable: string | null } | null = null;
  #running = false;
  #mcpConfig: RemoteMcpServer | null = null;
  #tapAddress: string | null = null;
  #missing: RemoteMacPermissionId[] = [];
  #wayland = false;
  #action: RemoteObservedAction | null = null;
  #pointer: RemoteObservedPointer | null = null;

  constructor(options: RemoteCuaBridgeOptions) {
    this.#options = options;
  }

  get running(): boolean {
    return this.#running;
  }
  get mcpConfig(): RemoteMcpServer | null {
    return this.#mcpConfig;
  }
  get tapAddress(): string | null {
    return this.#tapAddress;
  }
  get missingPermissions(): RemoteMacPermissionId[] {
    return this.#missing;
  }
  get waylandInputRefused(): boolean {
    return this.#wayland;
  }

  lastAction(maxAgeMs: number, now = Date.now()): RemoteObservedAction | null {
    const action = this.#action;
    return action && now - action.at <= maxAgeMs ? action : null;
  }

  lastPointer(maxAgeMs: number, now = Date.now()): RemoteObservedPointer | null {
    const pointer = this.#pointer;
    return pointer && now - pointer.at <= maxAgeMs ? pointer : null;
  }

  #hook(host: RemoteCuaHost): void {
    if (this.#hooked.has(host)) return;
    this.#hooked.add(host);
    host.onProcessEvent((event) => {
      // Events of a host we no longer use are stale.
      if (this.#supervised?.host !== host) return;
      switch (event.kind) {
        case "cuaState":
          this.#options.onState(event.state);
          break;
        case "cuaRunning":
          this.#running = event.running;
          this.#mcpConfig = event.running ? event.mcpConfig : null;
          if (!event.running) {
            this.#action = null;
            this.#pointer = null;
            this.#tapAddress = null;
          }
          this.#options.onRunning();
          break;
        case "cuaDiagnostic":
          this.#options.onDiagnostic?.(event.line);
          break;
        case "cuaToolCall":
          this.#options.onToolCall?.();
          break;
        case "cuaAction":
          this.#action = event.action;
          break;
        case "cuaPointer":
          this.#pointer = event.pointer;
          break;
        default:
          break;
      }
    });
  }

  #apply(snapshot: RemoteCuaSnapshot): void {
    this.#running = snapshot.running;
    this.#mcpConfig = snapshot.mcpConfig ?? (snapshot.running ? snapshot.mcpServer : null);
    this.#tapAddress = snapshot.tapAddress ?? null;
    this.#missing = snapshot.missingPermissions ?? [];
    this.#wayland = snapshot.waylandInputRefused ?? false;
    this.#options.onState(snapshot.state);
    this.#options.onRunning();
  }

  /** Make sure the host supervises this executable (a new host, or a driver found since the last call, starts a new supervision). */
  async #ensure(executable: string | null): Promise<RemoteCuaHost> {
    const host = this.#options.host();
    const current = this.#supervised;
    if (current && current.host === host && current.executable === executable) return host;
    this.#hook(host);
    this.#supervised = { host, executable };
    this.#running = false;
    this.#mcpConfig = null;
    const snapshot = await host.supervise({ ...this.#options.params(), executable });
    this.#apply(snapshot);
    return host;
  }

  async start(executable: string | null): Promise<void> {
    const host = await this.#ensure(executable);
    this.#apply(await host.cuaStart());
  }

  async stop(executable: string | null): Promise<void> {
    // Nothing is supervised yet: nothing runs.
    if (!this.#supervised) return;
    const host = await this.#ensure(executable);
    await host.cuaStopDriver();
    this.#apply(await host.cuaSnapshot());
  }

  /** `state()`: start the driver if needed, read permissions, return the state. */
  async state(executable: string | null): Promise<RemoteComputerUseState> {
    const host = await this.#ensure(executable);
    const { state } = await host.cuaState();
    this.#apply(await host.cuaSnapshot());
    return state;
  }

  async warmUp(executable: string | null): Promise<void> {
    const host = await this.#ensure(executable);
    this.#apply(await host.cuaWarmUp());
  }

  async requireRestart(executable: string | null): Promise<void> {
    const host = await this.#ensure(executable);
    await host.cuaRequireRestart();
  }
}
