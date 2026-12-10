// @vitest-environment node
import { ChildProcess, type SpawnOptions } from "node:child_process";
import { existsSync } from "node:fs";
import { mkdtemp, readFile, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createInterface } from "node:readline";
import { PassThrough, Writable } from "node:stream";
import type { ServerSummary } from "@codebot/contracts/ipc";
import { Effect } from "effect";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { formatLocalServerReady } from "../local-server-child";
import { LocalServers, type LocalServersOptions, type SpawnChild } from "../local-servers/local-servers";
import type { LocalServerAttachInput } from "../remote-server-manager";
import { RustBridgeClient, RustBridgeUnavailableError } from "./client";
import { onJsonLines } from "./json-lines";
import {
  controlDescriptor,
  LOCAL_SERVER_PROCESS,
  type LocalServerProcessRpc,
  RustLocalServerProcess,
  rustLocalServerSpawn,
  rustLocalServersEnabled,
} from "./workspace-children";

const FLAG_ON = { CODEBOT_RUST_WORKSPACE: "1" };
const READY = {
  serverId: "server-on-this-computer",
  serverName: "Design studio",
  apiUrl: "http://127.0.0.1:45123",
  fingerprint: "fingerprint-1",
  publicKey: "public-key-1",
  ownerMemberId: "owner-member-1",
};
const MACHINE_TOKEN = "machine-token-of-the-server-on-this-computer";

/** The fields the adapter sends (`id` always; the others depend on the method). */
interface CallParams {
  id: string;
  executable?: string;
  args?: string[];
  env?: Record<string, string>;
  cwd?: string;
  controlFd?: number;
  windowsHide?: boolean;
  data?: string;
  signal?: string;
}

interface Call {
  method: string;
  params: CallParams;
}

function isText(value: unknown): value is string {
  return typeof value === "string";
}

function isTextRecord(value: unknown): value is Record<string, string> {
  return typeof value === "object" && value !== null && !Array.isArray(value) && Object.values(value).every(isText);
}

/** Checks a request of the adapter and keeps the fields it may send. */
function callParams(params: unknown): CallParams {
  if (typeof params !== "object" || params === null || !("id" in params) || !isText(params.id))
    throw new Error("The adapter sent a request without an id.");
  return {
    id: params.id,
    ...("executable" in params && isText(params.executable) ? { executable: params.executable } : {}),
    ...("args" in params && Array.isArray(params.args) && params.args.every(isText) ? { args: params.args } : {}),
    ...("env" in params && isTextRecord(params.env) ? { env: params.env } : {}),
    ...("cwd" in params && isText(params.cwd) ? { cwd: params.cwd } : {}),
    ...("controlFd" in params && typeof params.controlFd === "number" ? { controlFd: params.controlFd } : {}),
    ...("windowsHide" in params && typeof params.windowsHide === "boolean" ? { windowsHide: params.windowsHide } : {}),
    ...("data" in params && isText(params.data) ? { data: params.data } : {}),
    ...("signal" in params && isText(params.signal) ? { signal: params.signal } : {}),
  };
}

/** A stand-in for the core: records requests and lets the test send the process events. */
class FakeCore implements LocalServerProcessRpc {
  readonly calls: Call[] = [];
  readonly events = new Set<(event: string, payload: unknown) => void>();
  readonly statuses = new Set<(status: RustBridgeClient["status"]) => void>();
  onSpawn: (id: string) => void = () => undefined;
  onKill: (id: string, signal: string) => void = () => undefined;
  onEndInput: (id: string) => void = () => undefined;
  failSpawn: Error | null = null;

  request = (async (method: string, params?: unknown) => {
    const body = callParams(params);
    this.calls.push({ method, params: body });
    const id = body.id;
    if (method === LOCAL_SERVER_PROCESS.spawn) {
      if (this.failSpawn) throw this.failSpawn;
      queueMicrotask(() => this.onSpawn(id));
      return { pid: 4242 };
    }
    if (method === LOCAL_SERVER_PROCESS.write) return { written: true };
    if (method === LOCAL_SERVER_PROCESS.endInput) {
      queueMicrotask(() => this.onEndInput(id));
      return { ended: true };
    }
    if (method === LOCAL_SERVER_PROCESS.kill) {
      queueMicrotask(() => this.onKill(id, String(body.signal)));
      return { sent: true };
    }
    throw new Error(`unexpected ${method}`);
    // biome-ignore lint/nursery/noUnsafeTypeAssertion: test double of the generic request method.
  }) as LocalServerProcessRpc["request"];

  onEvent: LocalServerProcessRpc["onEvent"] = (listener) => {
    this.events.add(listener);
    return () => this.events.delete(listener);
  };

  onStatus: LocalServerProcessRpc["onStatus"] = (listener) => {
    this.statuses.add(listener);
    return () => this.statuses.delete(listener);
  };

  emit(event: string, payload: unknown): void {
    for (const listener of this.events) listener(event, payload);
  }

  line(id: string, line: string): void {
    this.emit(LOCAL_SERVER_PROCESS.line, { id, line });
  }

  exit(id: string, code: number | null, signal: string | null): void {
    this.emit(LOCAL_SERVER_PROCESS.exit, { id, code, signal });
  }

  status(status: RustBridgeClient["status"]): void {
    for (const listener of this.statuses) listener(status);
  }

  of(method: string): Call[] {
    return this.calls.filter((call) => call.method === method);
  }
}

function lines(child: ChildProcess): string[] {
  const seen: string[] = [];
  if (child.stdout) createInterface({ input: child.stdout }).on("line", (line) => seen.push(line));
  return seen;
}

function settle(): Promise<void> {
  return new Promise((resolve) => setTimeout(resolve, 10));
}

describe("rustLocalServerSpawn", () => {
  it("is on with CODEBOT_RUST_WORKSPACE or with the localServers group routed to the core", () => {
    expect(rustLocalServersEnabled({})).toBe(false);
    expect(rustLocalServersEnabled({ CODEBOT_RUST_WORKSPACE: "0" })).toBe(false);
    expect(rustLocalServersEnabled({ CODEBOT_RUST_WORKSPACE: " Yes " })).toBe(true);
    expect(rustLocalServersEnabled({ CODEBOT_RUST_CORE: "1", CODEBOT_RUST_GROUPS: "explorer, localServers" })).toBe(
      true,
    );
    expect(rustLocalServersEnabled({ CODEBOT_RUST_CORE: "1", CODEBOT_RUST_GROUPS: "explorer" })).toBe(false);
    // A group is routed only while the core is on.
    expect(rustLocalServersEnabled({ CODEBOT_RUST_GROUPS: "localServers" })).toBe(false);
    const routed = { CODEBOT_RUST_CORE: "1", CODEBOT_RUST_GROUPS: "localServers" };
    expect(rustLocalServerSpawn(() => new FakeCore(), { env: routed })).toBeTypeOf("function");
  });

  it("is off by default, and starts in Node while the core is not ready or for a stdio LocalServers does not use", () => {
    const core = new FakeCore();
    expect(rustLocalServerSpawn(() => core, { env: {} })).toBeNull();
    const nodeChild = new ChildProcess();
    const fallbackCalls: unknown[] = [];
    const fallback: SpawnChild = (command, args) => {
      fallbackCalls.push([command, args]);
      return nodeChild;
    };
    const spawn = rustLocalServerSpawn(() => undefined, { env: FLAG_ON, fallback });
    expect(spawn?.("/app", ["--x"], {})).toBe(nodeChild);
    expect(fallbackCalls).toEqual([["/app", ["--x"]]]);
    const viaCore = rustLocalServerSpawn(() => core, { env: FLAG_ON, fallback });
    expect(viaCore?.("/app", [], {})).toBeInstanceOf(RustLocalServerProcess);
    expect(viaCore?.("C:\\app.exe", [], { stdio: ["ignore", "pipe", "pipe", "pipe"] })).toBeInstanceOf(
      RustLocalServerProcess,
    );
    expect(fallbackCalls).toHaveLength(1);
    expect(viaCore?.("/app", ["--inherit"], { stdio: "inherit" })).toBe(nodeChild);
    expect(fallbackCalls).toEqual([
      ["/app", ["--x"]],
      ["/app", ["--inherit"]],
    ]);
    // Only the two processes above reached the core.
    expect(core.of(LOCAL_SERVER_PROCESS.spawn)).toHaveLength(2);
  });

  it("takes the control descriptor from Node's stdio like Node fills it in", () => {
    expect(controlDescriptor(undefined)).toBe(0);
    expect(controlDescriptor("pipe")).toBe(0);
    expect(controlDescriptor(["pipe", "pipe", "pipe"])).toBe(0);
    expect(controlDescriptor([])).toBe(0);
    expect(controlDescriptor([undefined, null, "pipe", "ignore"])).toBe(0);
    expect(controlDescriptor(["ignore", "pipe", "pipe", "pipe"])).toBe(3);
    expect(controlDescriptor(["ignore", undefined, undefined, "pipe", null])).toBe(3);
    expect(controlDescriptor(["ignore", "pipe", "pipe"])).toBeNull();
    expect(controlDescriptor(["pipe", "pipe", "pipe", "pipe"])).toBeNull();
    expect(controlDescriptor(["ignore", "pipe", "pipe", "pipe", "pipe"])).toBeNull();
    expect(controlDescriptor(["pipe", "inherit", "pipe"])).toBeNull();
    expect(controlDescriptor(["pipe", "pipe", "pipe", "ipc"])).toBeNull();
    expect(controlDescriptor("ignore")).toBeNull();
    expect(controlDescriptor("overlapped")).toBeNull();
  });
});

describe("RustLocalServerProcess", () => {
  it("starts the process in the core and gives its lines, input, signals and end as a ChildProcess", async () => {
    const core = new FakeCore();
    const options: SpawnOptions = { env: { PATH: "/usr/bin", GONE: undefined, CODEBOT_LOCAL_SERVER_SECRET: "s" } };
    const child = new RustLocalServerProcess(core, "/app/CodeBot", ["--user-data-dir=/data"], options);
    const seen = lines(child);
    const exits: unknown[] = [];
    child.once("exit", (code, signal) => exits.push([code, signal]));
    expect(child.pid).toBeUndefined();
    await settle();
    expect(core.of(LOCAL_SERVER_PROCESS.spawn)).toEqual([
      {
        method: LOCAL_SERVER_PROCESS.spawn,
        params: {
          id: child.processId,
          executable: "/app/CodeBot",
          args: ["--user-data-dir=/data"],
          env: { PATH: "/usr/bin", CODEBOT_LOCAL_SERVER_SECRET: "s" },
          controlFd: 0,
          windowsHide: false,
        },
      },
    ]);
    expect(child.pid).toBe(4242);

    core.line(child.processId, "first");
    core.line("another-process", "not mine");
    core.line(child.processId, "");
    child.stdin?.write('{"type":"publish","machineToken":"t"}\n');
    await settle();
    expect(seen).toEqual(["first", ""]);
    expect(core.of(LOCAL_SERVER_PROCESS.write).map((call) => call.params.data)).toEqual([
      '{"type":"publish","machineToken":"t"}\n',
    ]);

    // `terminate` of LocalServers: end the input, then SIGTERM; the end comes from the core.
    const ended = new Promise<void>((resolve) => child.stdin?.end(resolve));
    expect(child.kill("SIGTERM")).toBe(true);
    expect(child.kill("SIGHUP")).toBe(false);
    await ended;
    await settle();
    expect(core.calls.slice(-2).map((call) => [call.method, call.params.signal])).toEqual([
      [LOCAL_SERVER_PROCESS.endInput, undefined],
      [LOCAL_SERVER_PROCESS.kill, "SIGTERM"],
    ]);
    expect(child.exitCode).toBeNull();
    core.exit(child.processId, null, "SIGTERM");
    expect(exits).toEqual([[null, "SIGTERM"]]);
    expect(child.signalCode).toBe("SIGTERM");
    expect(child.exitCode).toBeNull();
    expect(child.kill("SIGKILL")).toBe(false);
    core.exit(child.processId, 0, null);
    expect(exits).toHaveLength(1);
    expect(core.events.size + core.statuses.size).toBe(0);
  });

  it("gives LocalServers the lines a Node child gives (onJsonLines on the same bytes)", async () => {
    // Output with CRLF, a lone CR, U+2028 and U+2029, and a last line without "\n". The core cuts it at "\n" only
    // (crates/workspace/src/children.rs, test `cuts_lines_at_newlines_only` on the same bytes) into these events.
    const output = "one\r\ntwo\rthree\n\u2028x\u2029\nlast\r";
    const events = ["one\r", "two\rthree", "\u2028x\u2029", "last\r"];
    const core = new FakeCore();
    const child = new RustLocalServerProcess(core, "/app", [], {});
    await settle();
    const viaCore: string[] = [];
    if (child.stdout) onJsonLines(child.stdout, (line) => viaCore.push(line));
    for (const line of events) core.line(child.processId, line);
    core.exit(child.processId, 0, null);
    const fromNode: string[] = [];
    const stdout = new PassThrough();
    onJsonLines(stdout, (line) => fromNode.push(line));
    stdout.end(output);
    await settle();
    expect(fromNode).toEqual(["one", "two\rthree", "\u2028x\u2029", "last"]);
    expect(viaCore).toEqual(fromNode);
  });

  it("writes the control lines to descriptor 3 when stdio asks for it (LocalServers on Windows)", async () => {
    const core = new FakeCore();
    const options: SpawnOptions = { stdio: ["ignore", "pipe", "pipe", "pipe"], windowsHide: true, env: {} };
    const child = new RustLocalServerProcess(core, "C:\\CodeBot\\CodeBot.exe", [], options);
    await settle();
    expect(core.of(LOCAL_SERVER_PROCESS.spawn).map((call) => [call.params.controlFd, call.params.windowsHide])).toEqual(
      [[3, true]],
    );
    expect(child.stdin).toBeNull();
    expect(child.stdio[0]).toBeNull();
    const control = child.stdio[3];
    if (!(control instanceof Writable)) throw new Error("stdio[3] is the control pipe");
    expect(child.stdio[1]).toBe(child.stdout);
    control.write('{"type":"unpublish"}\n');
    await new Promise<void>((resolve) => control.end(resolve));
    await settle();
    expect(core.calls.slice(1).map((call) => [call.method, call.params.data])).toEqual([
      [LOCAL_SERVER_PROCESS.write, '{"type":"unpublish"}\n'],
      [LOCAL_SERVER_PROCESS.endInput, undefined],
    ]);
    // Node on Windows: after a kill, `exit` has the signal and no code.
    core.exit(child.processId, null, "SIGKILL");
    expect([child.exitCode, child.signalCode]).toEqual([null, "SIGKILL"]);
  });

  it("refuses a stdio that LocalServers does not use, without asking the core", async () => {
    const core = new FakeCore();
    const child = new RustLocalServerProcess(core, "/app", [], { stdio: ["pipe", "pipe", "pipe", "pipe"] });
    const error = await new Promise<Error>((resolve) => child.once("error", resolve));
    expect(error.message).toContain("stdio");
    expect(core.calls).toEqual([]);
  });

  it("reports a process that cannot start as an error, like Node", async () => {
    const core = new FakeCore();
    core.failSpawn = new Error("No such file or directory (os error 2)");
    const child = new RustLocalServerProcess(core, "/missing", [], {});
    const events: string[] = [];
    child.on("exit", () => events.push("exit"));
    const error = await new Promise<Error>((resolve) => child.once("error", resolve));
    expect(error.message).toContain("No such file");
    expect(events).toEqual([]);
    expect(child.exitCode).toBe(-1);
    expect(child.kill()).toBe(false);
    child.stdin?.write("x\n");
    await settle();
    expect(core.of(LOCAL_SERVER_PROCESS.write)).toEqual([]);
  });

  it("ends when the core stops, so LocalServers can start it again", async () => {
    const core = new FakeCore();
    const child = new RustLocalServerProcess(core, "/app", [], {});
    await settle();
    const exit = new Promise<unknown[]>((resolve) => child.once("exit", (...args) => resolve(args)));
    core.status("restarting");
    expect(await exit).toEqual([null, null]);
    expect(child.exitCode).toBe(-1);
  });

  it("takes only well-formed events of its own process, and only known signal names", async () => {
    const core = new FakeCore();
    const child = new RustLocalServerProcess(core, "/app", [], {});
    const seen = lines(child);
    await settle();
    const exits: unknown[] = [];
    child.on("exit", (code, signal) => exits.push([code, signal]));
    core.emit(LOCAL_SERVER_PROCESS.exit, null);
    core.emit(LOCAL_SERVER_PROCESS.exit, { id: 7, code: 0 });
    core.emit(LOCAL_SERVER_PROCESS.line, { id: child.processId, line: 7 });
    core.emit(LOCAL_SERVER_PROCESS.line, { id: child.processId });
    core.exit("another-process", 0, null);
    expect(exits).toEqual([]);
    core.exit(child.processId, 3, "SIGNOTREAL");
    expect(exits).toEqual([[3, null]]);
    expect(child.exitCode).toBe(3);
    expect(child.signalCode).toBeNull();
    expect(seen).toEqual([]);
  });

  it("fails the start when the core goes away first", async () => {
    const core = new FakeCore();
    core.failSpawn = new RustBridgeUnavailableError("The Rust sidecar is not ready (restarting).");
    const child = new RustLocalServerProcess(core, "/app", [], {});
    await expect(new Promise((_, reject) => child.once("error", reject))).rejects.toBeInstanceOf(
      RustBridgeUnavailableError,
    );
  });
});

function summary(input: LocalServerAttachInput): ServerSummary {
  return {
    notificationsMuted: false,
    notificationsMutedUntil: null,
    notificationLevel: "all",
    id: input.serverId,
    kind: "remote",
    apiUrl: READY.apiUrl,
    remoteDesktopAvailable: false,
    logoUrl: null,
    name: READY.serverName,
    role: "owner",
    state: "online",
    active: false,
    thisComputer: true,
  };
}

let root: string;

beforeEach(async () => {
  root = await mkdtemp(join(tmpdir(), "codebot-rust-local-servers-"));
});

afterEach(async () => {
  await rm(root, { recursive: true, force: true });
});

function localServers(
  spawn: SpawnChild,
  command: LocalServersOptions["command"],
  warnings: string[],
  platform: NodeJS.Platform = "darwin",
): LocalServers {
  return new LocalServers({
    registryPath: join(root, "codebot-local-servers-v1.json"),
    userDataRoot: join(root, "local-servers"),
    agentRoot: join(root, "CodeBot", "Servers"),
    runtimeRoot: join(root, "provider-runtimes"),
    cipher: {
      encrypt: (value) => Buffer.from(`sealed:${value}`).reverse(),
      decrypt: (value) => Buffer.from(value).reverse().toString().slice("sealed:".length),
    },
    remoteServers: {
      setThisComputerServers: () => undefined,
      setRegisteredThisComputerServers: () => undefined,
      attachLocalServer: (input) => Effect.succeed(summary(input)),
      detachLocalServer: () => Effect.void,
    },
    account: {
      accountId: () => "account-1",
      register: () => Effect.void,
      credential: () => MACHINE_TOKEN,
      listMembers: () => Effect.succeed([]),
      remove: () => Effect.void,
      apiOrigin: "https://api.codebot.example",
      requestAuthorized: () => Effect.succeed(null),
      downloadAuthorized: () => Effect.succeed(new Uint8Array()),
    },
    command,
    trash: () => Promise.resolve(),
    log: { info: () => undefined, warn: (message) => warnings.push(message) },
    platform,
    spawn,
  });
}

describe("LocalServers over the core", () => {
  it("starts, publishes to the control input only, and stops a server through the core", async () => {
    const core = new FakeCore();
    core.onSpawn = (id) => core.line(id, formatLocalServerReady(READY).trimEnd());
    // Like a real process, it ends a moment after the signal.
    core.onKill = (id, signal) => setTimeout(() => core.exit(id, null, signal), 20);
    const spawn = rustLocalServerSpawn(() => core, { env: FLAG_ON });
    if (!spawn) throw new Error("the flag is on");
    const warnings: string[] = [];
    const servers = localServers(
      spawn,
      { executable: "/Applications/CodeBot.app/Contents/MacOS/CodeBot", args: [] },
      warnings,
    );
    await Effect.runPromise(servers.load());
    await Effect.runPromise(servers.initialize());
    await Effect.runPromise(servers.create(READY.serverName, "device"));
    expect(servers.list().servers).toEqual([{ serverId: READY.serverId, name: READY.serverName, published: true }]);
    expect([...servers.pids()]).toEqual([4242]);

    const [started] = core.of(LOCAL_SERVER_PROCESS.spawn);
    expect(started?.params.args).toEqual([expect.stringMatching(/^--user-data-dir=/u)]);
    expect(JSON.stringify(started?.params.args)).not.toContain(MACHINE_TOKEN);
    const written = core.of(LOCAL_SERVER_PROCESS.write).map((call) => String(call.params.data));
    expect(written.join("")).toContain(MACHINE_TOKEN);

    await Effect.runPromise(servers.stop());
    // `terminate`: the input ends after the writes before it, SIGTERM goes at once (as with a Node child).
    expect(core.of(LOCAL_SERVER_PROCESS.kill).map((call) => call.params.signal)).toEqual(["SIGTERM"]);
    expect(core.of(LOCAL_SERVER_PROCESS.endInput)).toHaveLength(1);
    expect([...servers.pids()]).toEqual([]);
    expect(warnings).toEqual([]);
  });

  it("on Windows, sends the control lines to descriptor 3 and stops a server by ending them", async () => {
    const core = new FakeCore();
    core.onSpawn = (id) => core.line(id, formatLocalServerReady(READY).trimEnd());
    // Like the real child, it quits when its control input ends.
    core.onEndInput = (id) => setTimeout(() => core.exit(id, 0, null), 20);
    const spawn = rustLocalServerSpawn(() => core, { env: FLAG_ON });
    if (!spawn) throw new Error("the flag is on");
    const warnings: string[] = [];
    const servers = localServers(
      spawn,
      { executable: "C:\\Program Files\\CodeBot\\CodeBot.exe", args: [] },
      warnings,
      "win32",
    );
    await Effect.runPromise(servers.load());
    await Effect.runPromise(servers.initialize());
    await Effect.runPromise(servers.create(READY.serverName, "device"));
    expect(servers.list().servers).toEqual([{ serverId: READY.serverId, name: READY.serverName, published: true }]);
    const [started] = core.of(LOCAL_SERVER_PROCESS.spawn);
    expect([started?.params.controlFd, started?.params.windowsHide]).toEqual([3, true]);
    const written = core.of(LOCAL_SERVER_PROCESS.write).map((call) => String(call.params.data));
    expect(written.join("")).toContain(MACHINE_TOKEN);

    await Effect.runPromise(servers.stop());
    // `terminate` on Windows: no SIGTERM (it would end the process at once); the child quits when its input ends.
    expect(core.of(LOCAL_SERVER_PROCESS.kill)).toEqual([]);
    expect(core.of(LOCAL_SERVER_PROCESS.endInput)).toHaveLength(1);
    expect([...servers.pids()]).toEqual([]);
    expect(warnings).toEqual([]);
  });
});

/** The first line of the file at `path` once it has one, waiting up to `waitMs`. */
async function firstLine(path: string, waitMs: number): Promise<string> {
  const end = Date.now() + waitMs;
  for (;;) {
    const text = await readFile(path, "utf8").catch(() => "");
    const newline = text.indexOf("\n");
    if (newline >= 0) return text.slice(0, newline);
    if (Date.now() > end) throw new Error(`${path} got no line in time.`);
    await new Promise((resolve) => setTimeout(resolve, 20));
  }
}

const target = process.env.CARGO_TARGET_DIR ?? "";
const binary = join(target, "debug", process.platform === "win32" ? "codebot-core.exe" : "codebot-core");
const built = target !== "" && existsSync(binary);

describe("LocalServers over the real codebot-core", () => {
  it.skipIf(!built)(
    "runs a server process in the core: ready line, control input, end on stop",
    async () => {
      const client = new RustBridgeClient({ command: binary });
      await client.start();
      try {
        const spawn = rustLocalServerSpawn(() => client, { env: FLAG_ON });
        if (!spawn) throw new Error("the flag is on");
        const control = join(root, "control.log");
        // A stand-in server in Node: prints the ready line, keeps every control line, and quits when they end. It
        // opens the control lines like the app in server mode (`openLocalServerControl`): stdin, or descriptor 3 on
        // Windows.
        const script = [
          'const { appendFileSync } = require("node:fs");',
          'const { Socket } = require("node:net");',
          `process.stdout.write(${JSON.stringify(formatLocalServerReady(READY))});`,
          'const input = process.platform === "win32" ? new Socket({ fd: 3, readable: true, writable: false }) : process.stdin;',
          `require("node:readline").createInterface({ input }).on("line", (line) => appendFileSync(${JSON.stringify(control)}, line + "\\n"));`,
          'input.once("end", () => process.exit(0));',
        ].join("\n");
        const warnings: string[] = [];
        const servers = localServers(
          spawn,
          { executable: process.execPath, args: ["-e", script, "--"] },
          warnings,
          process.platform,
        );
        await Effect.runPromise(servers.load());
        await Effect.runPromise(servers.initialize());
        await Effect.runPromise(servers.create(READY.serverName, "device"));
        expect(servers.list().servers).toEqual([{ serverId: READY.serverId, name: READY.serverName, published: true }]);
        const [pid] = [...servers.pids()];
        expect(pid).toBeGreaterThan(0);
        // The publish line reaches the stand-in through the core. Wait for it before the stop: on macOS and Linux the
        // stop also sends SIGTERM, which ends a Node process before it reads the input that is still in the pipe.
        expect(JSON.parse(await firstLine(control, 10_000))).toEqual({ type: "publish", machineToken: MACHINE_TOKEN });
        await Effect.runPromise(servers.stop());
        expect([...servers.pids()]).toEqual([]);
        expect(() => process.kill(pid ?? 0, 0)).toThrow();
        expect(warnings).toEqual([]);
      } finally {
        await client.stop();
      }
    },
    30_000,
  );
});
