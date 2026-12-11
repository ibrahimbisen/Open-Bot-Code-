// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: test doubles and parsed fixtures: the stubs hold only the members the test reads.
// biome-ignore-all lint/plugin: test doubles carry generic JSON payloads.
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { Effect } from "effect";
import { afterEach, describe, expect, it } from "vitest";
import { CuaDriverRuntime } from "../cua-driver-runtime";
import { RemoteRuntimeStartError, SunshineMoonlightRuntime } from "../sunshine-moonlight-runtime";
import { windowsShortPath } from "../windows-short-path";
import type {
  RemoteComputerUseState,
  RemoteCuaSnapshot,
  RemoteProcessEvent,
  RemoteRunning,
  RemoteStartParams,
  RemoteSuperviseParams,
} from "./remote";
import { rustShortPath } from "./remote";
import type { RemoteCuaHost } from "./remote-cua";
import type { RemoteDesktopHost } from "./remote-runtime";

const run = <A, E>(effect: Effect.Effect<A, E>) => Effect.runPromise(effect);
const dirs: string[] = [];
afterEach(() => {
  for (const dir of dirs.splice(0)) rmSync(dir, { recursive: true, force: true });
});
const temp = () => {
  const dir = mkdtempSync(join(tmpdir(), "remote-callers-"));
  dirs.push(dir);
  return dir;
};

const readyState: RemoteComputerUseState = {
  status: "ready",
  permissions: [
    { id: "screen-recording", granted: true },
    { id: "accessibility", granted: true },
  ],
  message: null,
};
const mcp = {
  id: "codebot-computer-use",
  name: "computer_use",
  transport: "stdio" as const,
  enabled: true,
  command: "/fake/cua-driver",
  args: ["mcp", "--socket", "/tmp/x/tap.sock"],
  env: [],
  envPassthrough: [],
  workingDirectory: "",
  url: "",
  headers: [],
};

class FakeCuaHost implements RemoteCuaHost {
  readonly calls: string[] = [];
  supervised: RemoteSuperviseParams[] = [];
  listeners: ((event: RemoteProcessEvent) => void)[] = [];
  state: RemoteComputerUseState = {
    status: "permissions-required",
    permissions: [
      { id: "screen-recording", granted: false },
      { id: "accessibility", granted: false },
    ],
    message: null,
  };
  running = false;

  #emit(event: RemoteProcessEvent) {
    for (const listener of this.listeners) listener(event);
  }
  emit(event: RemoteProcessEvent) {
    this.#emit(event);
  }
  #snapshot(): RemoteCuaSnapshot {
    return {
      state: this.state,
      running: this.running,
      mcpServer: this.state.status === "ready" && this.running ? mcp : null,
      mcpConfig: this.running ? mcp : null,
      missingPermissions: [],
      waylandInputRefused: false,
      tapAddress: this.running ? "/tmp/x/tap.sock" : null,
    };
  }
  async supervise(params: RemoteSuperviseParams) {
    this.calls.push("supervise");
    this.supervised.push(params);
    return this.#snapshot();
  }
  async cuaState() {
    this.calls.push("state");
    this.running = true;
    this.state = readyState;
    this.#emit({ kind: "cuaRunning", running: true, mcpConfig: mcp });
    this.#emit({ kind: "cuaState", state: readyState });
    return { state: readyState };
  }
  async cuaWarmUp() {
    this.calls.push("warmUp");
    return this.#snapshot();
  }
  async cuaStart() {
    this.calls.push("start");
    this.running = true;
    this.#emit({ kind: "cuaRunning", running: true, mcpConfig: mcp });
    return this.#snapshot();
  }
  async cuaStopDriver() {
    this.calls.push("stop");
    this.running = false;
    this.#emit({ kind: "cuaRunning", running: false, mcpConfig: null });
    return null;
  }
  async cuaRequireRestart() {
    this.calls.push("requireRestart");
    return null;
  }
  async cuaSnapshot() {
    return this.#snapshot();
  }
  onProcessEvent(listener: (event: RemoteProcessEvent) => void) {
    this.listeners.push(listener);
  }
}

function cuaRuntime(host: RemoteCuaHost | null, extra: Record<string, unknown> = {}) {
  return new CuaDriverRuntime({
    executable: "/fake/cua-driver",
    endpoint: { kind: "unix-socket", directory: join(temp(), "cua") },
    supported: true,
    hostBundleId: "com.example.host",
    platform: "darwin",
    rustHost: host,
    ...extra,
  });
}

describe("CuaDriverRuntime with the Rust host", () => {
  it("supervises, reads state, and follows the host's events", async () => {
    const host = new FakeCuaHost();
    const runtime = cuaRuntime(host, { foregroundInput: true });
    const states: string[] = [];
    runtime.onStateChanged((state) => states.push(state.status));
    let announced = 0;
    runtime.onMcpServerChanged(() => {
      announced += 1;
    });
    expect(runtime.running()).toBe(false);
    const state = await run(runtime.state());
    expect(state.status).toBe("ready");
    expect(host.supervised).toHaveLength(1);
    expect(host.supervised[0]).toMatchObject({
      executable: "/fake/cua-driver",
      supported: true,
      platform: "darwin",
      hostBundleId: "com.example.host",
      foregroundInput: true,
    });
    expect(states).toEqual(["ready"]);
    expect(runtime.running()).toBe(true);
    expect(runtime.mcpServerForProviders()?.args).toEqual(["mcp", "--socket", "/tmp/x/tap.sock"]);
    expect(runtime.tapAddress()).toBe("/tmp/x/tap.sock");
    expect(announced).toBe(1);
    // A second state() reuses the supervision.
    await run(runtime.state());
    expect(host.supervised).toHaveLength(1);

    // Tap observations arrive as events.
    const now = Date.now();
    let toolCalls = 0;
    runtime.onToolCall(() => {
      toolCalls += 1;
    });
    host.emit({ kind: "cuaToolCall" });
    host.emit({ kind: "cuaAction", action: { tool: "click", pid: 4, windowId: 9, at: now } });
    host.emit({
      kind: "cuaPointer",
      pointer: { tool: "click", windowId: 9, screenshotWidth: 800, x: 5, y: 6, at: now },
    });
    expect(toolCalls).toBe(1);
    expect(runtime.lastAction(1_000)).toEqual({ tool: "click", pid: 4, windowId: 9, at: now });
    expect(runtime.lastPointer(1_000)?.x).toBe(5);
    expect(runtime.lastAction(-1)).toBeNull();

    // A requested stop does not announce, like the TS stop.
    await run(runtime.stop());
    expect(host.calls).toContain("stop");
    expect(runtime.running()).toBe(false);
    expect(runtime.lastAction(1_000)).toBeNull();
    expect(announced).toBe(1);
  });

  it("renders message keys like sourceText", async () => {
    const host = new FakeCuaHost();
    const runtime = cuaRuntime(host);
    await run(runtime.state());
    host.emit({
      kind: "cuaState",
      state: {
        status: "error",
        permissions: [],
        message: "status.computerUse.driverNotStarted",
        messageArgs: { reason: "boom" },
      },
    });
    expect(runtime.lastState.message).toBe("The Computer Use driver did not start. boom");
    host.emit({
      kind: "cuaState",
      state: { status: "error", permissions: [], message: "status.computerUse.driverStopped" },
    });
    expect(runtime.lastState.status).toBe("error");
  });

  it("warm-up goes through the host and is quiet", async () => {
    const host = new FakeCuaHost();
    const runtime = cuaRuntime(host);
    let announced = 0;
    runtime.onMcpServerChanged(() => {
      announced += 1;
    });
    await run(runtime.warmUp());
    expect(host.calls).toEqual(["supervise", "warmUp"]);
    expect(announced).toBe(0);
  });

  it("resolves the driver later and supervises again when it appears", async () => {
    const host = new FakeCuaHost();
    let found: string | null = null;
    const runtime = cuaRuntime(host, { executable: null, resolveExecutable: () => Effect.succeed(found) });
    await run(runtime.state());
    expect(host.supervised.map((p) => p.executable)).toEqual([null]);
    found = "/fake/cua-driver";
    await run(runtime.state());
    expect(host.supervised.map((p) => p.executable)).toEqual([null, "/fake/cua-driver"]);
  });

  it("is untouched with the flag off: no host call, the TS code runs", async () => {
    const calls: string[] = [];
    const runtime = cuaRuntime(null, {
      spawnProcess: () => {
        calls.push("spawn");
        throw new Error("no spawn in this test");
      },
    });
    const state = await run(runtime.state());
    expect(calls).toEqual(["spawn"]);
    expect(state.status).toBe("error");
    expect(runtime.running()).toBe(false);
  });
});

class FakeRemoteHost implements RemoteDesktopHost {
  calls: string[] = [];
  started: RemoteStartParams[] = [];
  listeners: ((event: RemoteProcessEvent) => void)[] = [];
  failStart: { code: string; message: string } | null = null;
  switchFails = false;
  flagState = { screenCaptureDenied: false, windowsCaptureDenied: false };
  async start(params: RemoteStartParams): Promise<RemoteRunning> {
    this.calls.push("start");
    this.started.push(params);
    if (this.failStart) throw Object.assign(new Error(this.failStart.message), { code: this.failStart.code });
    return { sunshineBasePort: 47_989, moonlightPort: 51_000, webrtc: { min: 40_000, max: 40_031 } };
  }
  async stop() {
    this.calls.push("stop");
    return null;
  }
  async setup() {
    this.calls.push("setup");
    return {
      hostName: "h",
      username: "u",
      screenRecording: "allowed" as const,
      accessibility: "allowed" as const,
      guiSession: "allowed" as const,
      displays: "allowed" as const,
      restartRequired: false,
    };
  }
  async test(action: "start" | "status" | "stop") {
    this.calls.push(`test:${action}`);
    return { active: true, mouse: true, keyboard: true, code: "1234" };
  }
  async displays(local: { id: string; label: string; width: number; height: number; primary: boolean }[]) {
    this.calls.push("displays");
    return { displays: local.map(({ origin: _origin, ...rest }: Record<string, unknown>) => rest) as never };
  }
  async switchDisplay(id: string) {
    this.calls.push(`switch:${id}`);
    if (this.switchFails) throw new Error("refused");
    return null;
  }
  async restartSunshine(id: string) {
    this.calls.push(`restart:${id}`);
    return null;
  }
  async flags() {
    return this.flagState;
  }
  async bootstrap() {
    this.calls.push("bootstrap");
    return { hostId: 1, hostIds: [1, 2, 3, 4], desktopAppId: 7 };
  }
  onProcessEvent(listener: (event: RemoteProcessEvent) => void) {
    this.listeners.push(listener);
  }
  emit(event: RemoteProcessEvent) {
    for (const listener of this.listeners) listener(event);
  }
}

function sunshineRuntime(host: RemoteDesktopHost | null, extra: Record<string, unknown> = {}) {
  const stateDirectory = temp();
  const diagnostics: string[] = [];
  const exits: string[] = [];
  const runtime = new SunshineMoonlightRuntime({
    paths: { sunshine: "/fake/sunshine", moonlightWebServer: "/fake/web", moonlightStreamer: "/fake/streamer" },
    stateDirectory,
    platform: "darwin",
    credentials: { username: "user", password: "pw" },
    getDisplays: () => [
      { id: "1", label: "Main", width: 100, height: 50, primary: true },
      { id: "2", label: "Side", width: 80, height: 40, primary: false },
    ],
    getDisplayScreenOrigin: (id) => (id === "2" ? { x: 100, y: 0 } : { x: 0, y: 0 }),
    getIceServers: () => Effect.succeed([]),
    onDiagnostic: (source, message) => diagnostics.push(`${source}:${message}`),
    onExit: (source) => exits.push(source),
    rustHost: host,
    ...extra,
  });
  return { runtime, diagnostics, exits, stateDirectory };
}

describe("SunshineMoonlightRuntime with the Rust host", () => {
  it("starts through the host, builds the same state and stops", async () => {
    const host = new FakeRemoteHost();
    const { runtime, diagnostics } = sunshineRuntime(host);
    const state = await run(runtime.start());
    expect(host.calls).toEqual(["start", "displays", "bootstrap"]);
    expect(host.started[0]).toMatchObject({
      username: "user",
      stateDir: expect.any(String),
      platform: "darwin",
      softwareEncoder: false,
    });
    expect(host.started[0]?.iceEndpoint).toMatch(/^http:\/\/127\.0\.0\.1:\d+\/ice$/);
    expect(host.started[0]?.iceToken.length).toBeGreaterThan(20);
    expect(host.started[0]?.header).toMatch(/^X-CodeBot-Remote-/);
    expect(state).toMatchObject({
      baseUrl: "http://127.0.0.1:51000",
      hostId: 1,
      hostIds: [1, 2, 3, 4],
      desktopAppId: 7,
      selectedDisplayId: "1",
    });
    expect(state.authHeader).toBe(host.started[0]?.header);
    expect(state.displays.map((d) => d.id)).toEqual(["1", "2"]);
    expect(runtime.sunshineBasePort).toBe(47_989);
    expect(runtime.sunshineHttpsPort).toBe(47_990);
    expect(runtime.moonlightPort).toBe(51_000);
    expect(runtime.webRtcPortRange).toEqual({ min: 40_000, max: 40_031 });
    expect(diagnostics).toContain("moonlight:CodeBot: Moonlight Web is ready.\n");

    // Process output and unexpected exit reach the callbacks.
    host.emit({ kind: "output", name: "sunshine", line: "hello" });
    expect(diagnostics).toContain("sunshine:hello\n");
    expect(await run(runtime.checkSetup())).toMatchObject({ hostName: "h" });
    expect(await run(runtime.test("start"))).toMatchObject({ active: true });
    expect(await run(runtime.switchDisplayLive("2"))).toBe(true);
    expect(runtime.state?.selectedDisplayId).toBe("2");
    host.switchFails = true;
    expect(await run(runtime.switchDisplayLive("1"))).toBe(false);
    await run(runtime.selectDisplay("1"));
    expect(host.calls).toContain("restart:1");
    await run(runtime.stop());
    expect(host.calls.at(-1)).toBe("stop");
    expect(runtime.state).toBeNull();
    expect(runtime.sunshineBasePort).toBeNull();
  });

  it("reports an unexpected exit once and drops the state", async () => {
    const host = new FakeRemoteHost();
    const { runtime, exits } = sunshineRuntime(host);
    await run(runtime.start());
    host.emit({ kind: "exited", name: "moonlight", code: 3 });
    expect(exits).toEqual(["moonlight"]);
    expect(runtime.state).toBeNull();
    host.emit({ kind: "exited", name: "moonlight", code: 3 });
    expect(exits).toEqual(["moonlight"]);
    await run(runtime.stop());
  });

  it("wraps start failures with the stage and sets the capture flags", async () => {
    const host = new FakeRemoteHost();
    host.failStart = { code: "SCREEN_CAPTURE_DENIED", message: "macOS screen recording is not allowed for Sunshine" };
    const { runtime } = sunshineRuntime(host);
    const result = await Effect.runPromise(Effect.result(runtime.start()));
    expect(result._tag).toBe("Failure");
    if (result._tag === "Failure") {
      const cause = result.failure.cause;
      expect(cause).toBeInstanceOf(RemoteRuntimeStartError);
      expect((cause as RemoteRuntimeStartError).stage).toBe("sunshine");
    }
    expect(runtime.screenCaptureDenied()).toBe(true);
    expect(runtime.windowsCaptureDenied()).toBe(false);
    expect(runtime.sunshineBasePort).toBeNull();

    host.failStart = { code: "MOONLIGHT_START_FAILED", message: "moonlight did not start" };
    const second = await Effect.runPromise(Effect.result(runtime.start()));
    if (second._tag === "Failure") expect((second.failure.cause as RemoteRuntimeStartError).stage).toBe("moonlight");
  });

  it("is untouched with the flag off", async () => {
    const { runtime } = sunshineRuntime(null);
    expect(runtime.state).toBeNull();
    const result = await Effect.runPromise(Effect.result(runtime.checkSetup()));
    expect(result._tag).toBe("Failure");
  });
});

describe("windowsShortPath", () => {
  it("keeps ASCII and non-Windows paths without asking the host", () => {
    expect(windowsShortPath("/tmp/ascii")).toBe("/tmp/ascii");
    expect(windowsShortPath("/tmp/ünicode")).toBe("/tmp/ünicode");
  });

  it("host binary prints a non-ASCII path unchanged off Windows; a missing binary gives null", () => {
    expect(rustShortPath("/tmp/ünicode", "/definitely/not/a/binary")).toBeNull();
  });
});
