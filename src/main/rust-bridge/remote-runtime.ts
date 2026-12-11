// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: JSON from the Rust host and the platform has no static type; the endpoint decoders check the shape.
import type { RemoteLocalDisplay, RemoteRunning, RemoteRuntimePaths, RustRemoteHost } from "./remote";

/** The part of `RustRemoteHost` the remote desktop runtime uses (tests pass a fake). */
export type RemoteDesktopHost = Pick<
  RustRemoteHost,
  | "start"
  | "stop"
  | "setup"
  | "test"
  | "displays"
  | "switchDisplay"
  | "restartSunshine"
  | "flags"
  | "bootstrap"
  | "onProcessEvent"
>;

export type RemoteDesktopStage = "sunshine" | "moonlight" | "pairing";

/** A start failure with the stage that failed (the TS runtime wraps it in `RemoteRuntimeStartError`). */
export class RustRemoteDesktopStartError extends Error {
  constructor(
    readonly stage: RemoteDesktopStage,
    message: string,
    readonly code: string,
    /** Sunshine said it has no capture permission (macOS) or Windows refused duplication. */
    readonly denied: { screen: boolean; windows: boolean } = { screen: false, windows: false },
  ) {
    super(message);
    this.name = "RustRemoteDesktopStartError";
  }
}

export interface RustRemoteDesktopOptions {
  host: RemoteDesktopHost;
  paths: RemoteRuntimePaths;
  stateDirectory: string;
  platform: "darwin" | "win32" | "linux";
  credentials: { username: string; password: string };
  pairingName: string;
  header: string;
  /** Environment of the agent display, added to the children (TS `agentDisplayEnvironment`). */
  env: Record<string, string>;
  getDisplays: () => { id: string; label: string; width: number; height: number; primary: boolean }[];
  getDisplayScreenOrigin?: ((displayId: string) => { x: number; y: number } | undefined) | undefined;
  onDiagnostic?: ((source: "sunshine" | "moonlight", message: string) => void) | undefined;
  /** A child ended by itself while the runtime was up. */
  onExit?: ((source: "sunshine" | "moonlight", code: number | null) => void) | undefined;
}

export interface RustRemoteDesktopStarted {
  running: RemoteRunning;
  displays: { id: string; label: string; width: number; height: number; primary: boolean }[];
  selectedDisplayId: string | null;
  paired: { hostId: number; hostIds: number[]; desktopAppId: number };
}

function errorCode(error: unknown): string {
  return typeof error === "object" && error !== null && "code" in error && typeof error.code === "string"
    ? error.code
    : "";
}

function errorMessage(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

/**
 * Remote desktop launching through `codebot-remote-host`. The host starts Sunshine and Moonlight Web, checks readiness, pairs and
 * talks to the Sunshine REST API. The ICE helper server (it needs the TS TURN credentials) and the lifecycle stay in TS.
 */
export class RustRemoteDesktop {
  readonly #options: RustRemoteDesktopOptions;
  #selectedDisplayId: string | null = null;
  #up = false;
  #listening = false;

  constructor(options: RustRemoteDesktopOptions) {
    this.#options = options;
  }

  #listen(): void {
    if (this.#listening) return;
    this.#listening = true;
    this.#options.host.onProcessEvent((event) => {
      if (event.kind === "output") {
        // Same shape as TS `forwardDiagnosticLines`: one call per line, with its newline.
        this.#options.onDiagnostic?.(event.name, `${event.line}\n`);
      } else if (event.kind === "exited" && this.#up) {
        this.#options.onExit?.(event.name, event.code);
      }
    });
  }

  #localDisplays(): RemoteLocalDisplay[] {
    return this.#options.getDisplays().map((display) => {
      const origin = this.#options.getDisplayScreenOrigin?.(display.id);
      return { ...display, ...(origin ? { origin: [origin.x, origin.y] as [number, number] } : {}) };
    });
  }

  /** Marks the runtime as no longer up: exits of its children are expected from here on. */
  markDown(): void {
    this.#up = false;
  }

  async start(input: {
    iceEndpoint: string;
    iceToken: string;
    selectedDisplayId: string | null;
    softwareEncoder: boolean;
  }): Promise<RustRemoteDesktopStarted> {
    const { host } = this.#options;
    this.#listen();
    this.#selectedDisplayId = input.selectedDisplayId;
    let running: RemoteRunning;
    try {
      running = await host.start({
        paths: this.#options.paths,
        stateDir: this.#options.stateDirectory,
        platform: this.#options.platform,
        username: this.#options.credentials.username,
        password: this.#options.credentials.password,
        header: this.#options.header,
        pairingName: this.#options.pairingName,
        iceToken: input.iceToken,
        iceEndpoint: input.iceEndpoint,
        selectedDisplayId: input.selectedDisplayId,
        env: this.#options.env,
        softwareEncoder: input.softwareEncoder,
      });
    } catch (error) {
      const code = errorCode(error);
      const flags = await host.flags().catch(() => null);
      const screen = code === "SCREEN_CAPTURE_DENIED" || flags?.screenCaptureDenied === true;
      const windows = code === "WINDOWS_CAPTURE_DENIED" || flags?.windowsCaptureDenied === true;
      if (code === "MOONLIGHT_START_FAILED")
        throw new RustRemoteDesktopStartError("moonlight", errorMessage(error), code, { screen, windows });
      if (code === "PORTS_UNAVAILABLE") throw error;
      throw new RustRemoteDesktopStartError("sunshine", errorMessage(error), code, { screen, windows });
    }
    try {
      const { displays } = await host.displays(this.#localDisplays());
      const selected =
        this.#selectedDisplayId && displays.some((display) => display.id === this.#selectedDisplayId)
          ? this.#selectedDisplayId
          : (displays.find((display) => display.primary)?.id ?? displays[0]?.id ?? null);
      this.#selectedDisplayId = selected;
      const paired = await host.bootstrap();
      this.#up = true;
      return {
        running,
        displays,
        selectedDisplayId: selected,
        paired,
      };
    } catch (error) {
      await host.stop().catch(() => null);
      throw new RustRemoteDesktopStartError("pairing", errorMessage(error), errorCode(error));
    }
  }

  async stop(): Promise<void> {
    this.#up = false;
    await this.#options.host.stop().catch(() => null);
  }

  setup(): ReturnType<RemoteDesktopHost["setup"]> {
    return this.#options.host.setup();
  }

  test(action: "start" | "status" | "stop"): ReturnType<RemoteDesktopHost["test"]> {
    return this.#options.host.test(action);
  }

  /** Restart Sunshine on another display (the stream drops). */
  async selectDisplay(displayId: string): Promise<void> {
    this.#selectedDisplayId = displayId;
    await this.#options.host.restartSunshine(displayId);
  }

  /** `true` when Sunshine switched while streaming; `false` when it refused and a restart is needed. */
  async switchDisplayLive(displayId: string): Promise<boolean> {
    try {
      await this.#options.host.switchDisplay(displayId);
    } catch {
      return false;
    }
    this.#selectedDisplayId = displayId;
    return true;
  }

  flags(): ReturnType<RemoteDesktopHost["flags"]> {
    return this.#options.host.flags();
  }
}
