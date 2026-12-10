// biome-ignore-all lint: fixture recorder, run by hand (see vitest.config.ts).
// Records the real `LocalServers` (src/main/local-servers/local-servers.ts) and the `localServers` IPC handlers
// through scripted steps: fake children (no process starts), fake remote servers, account, cipher and trash, fake
// timers. Every effect is logged in order; crates/workspace-app/tests/local_servers.rs replays the same steps against
// the Rust port and compares. Writes crates/workspace-app/tests/fixtures/local-servers.json.
import { ChildProcess } from "node:child_process";
import { mkdtemp, readdir, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { PassThrough, Writable } from "node:stream";
import { Effect } from "effect";
import { afterAll, expect, it, vi } from "vitest";

vi.mock("electron", () => ({ ipcMain: { handle: vi.fn(), removeHandler: vi.fn() } }));
const ids: string[] = [];
let secretByte = 0;
vi.mock("node:crypto", async (original) => {
  const actual = await original<typeof import("node:crypto")>();
  return {
    ...actual,
    randomUUID: () =>
      new Error().stack?.includes("atomic-json-file") ? actual.randomUUID() : (ids.shift() ?? actual.randomUUID()),
    randomBytes: (size: number) => Buffer.alloc(size, ++secretByte),
  };
});

const { LocalServers } = await import("../../../src/main/local-servers/local-servers");
const { localServerIpcHandlers } = await import("../../../src/main/ipc/local-server-handlers");
const { RemoteWorkflowError } = await import("../../../src/main/remote-service-effects");

const realSetTimeout = globalThis.setTimeout;
const START = Date.UTC(2026, 0, 2, 3, 4, 5, 678);
const ORIGIN = "https://api.example.test";

type Step = Record<string, unknown> & { op: string };
type Effect_ = unknown;

function uuidFor(n: number): string {
  return `00000000-0000-4000-8000-${String(n).padStart(12, "0")}`;
}

function failure(message: string) {
  return new RemoteWorkflowError({ cause: new Error(message) } as never);
}

async function runScenario(name: string, steps: Step[]) {
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "setInterval", "clearInterval", "Date"] });
  vi.setSystemTime(START);
  const root = await mkdtemp(join(tmpdir(), "codebot-ls-record-"));
  ids.length = 0;
  for (let n = 1; n <= 20; n += 1) ids.push(uuidFor(n));
  secretByte = 0;
  const effects: Effect_[] = [];
  const norm = (value: unknown): unknown => JSON.parse(JSON.stringify(value ?? null).replaceAll(root, "<root>"));
  const log = (effect: Effect_) => effects.push(norm(effect));
  const config: Record<string, unknown> = {
    accountId: null,
    registerFails: false,
    membersFail: false,
    removeFails: false,
    attachFails: 0,
    termExits: true,
    requestFails: false,
  };
  const children: FakeChild[] = [];

  class FakeChild extends ChildProcess {
    readonly n: number;
    readonly out = new PassThrough();
    constructor(n: number) {
      super();
      this.n = n;
      Object.defineProperty(this, "pid", { value: 1000 + n });
      const self = this;
      class Control extends Writable {
        override end(...args: unknown[]) {
          log({ endInput: self.n });
          return (super.end as (...a: unknown[]) => this)(...args);
        }
      }
      this.stdin = new Control({
        write(chunk: Buffer, _encoding, callback) {
          log({ write: { child: n, data: chunk.toString() } });
          callback();
        },
      });
      this.stdout = this.out;
      this.stderr = new PassThrough();
    }
    override kill(signal?: NodeJS.Signals | number): boolean {
      log({ kill: { child: this.n, signal } });
      if (signal === "SIGKILL" || config.termExits) setImmediate(() => this.finish(null, String(signal)));
      return true;
    }
    finish(code: number | null, signal: string | null) {
      if (this.exitCode !== null || this.signalCode !== null) return;
      (this as { exitCode: number | null }).exitCode = code;
      (this as { signalCode: string | null }).signalCode = signal;
      this.emit("exit", code, signal);
    }
  }

  const ENV_KEYS = [
    "KEEP_ME",
    "ELECTRON_RUN_AS_NODE",
    "CODEBOT_DEV_FLAG",
    "CLAUDE_CONFIG_DIR",
    "CODEX_HOME",
    "GROK_HOME",
    "CODEBOT_LOCAL_SERVER_CHILD",
    "CODEBOT_LOCAL_SERVER_ROOT",
    "CODEBOT_LOCAL_SERVER_RUNTIMES",
    "CODEBOT_LOCAL_SERVER_NAME",
    "CODEBOT_LOCAL_SERVER_SECRET",
  ];
  process.env.KEEP_ME = "kept";
  process.env.ELECTRON_RUN_AS_NODE = "1";
  process.env.CODEBOT_DEV_FLAG = "dev";
  for (const key of ["CLAUDE_CONFIG_DIR", "CODEX_HOME", "GROK_HOME"]) delete process.env[key];

  const servers = new LocalServers({
    registryPath: join(root, "codebot-local-servers-v1.json"),
    userDataRoot: join(root, "local-servers"),
    agentRoot: join(root, "agents"),
    runtimeRoot: join(root, "runtimes"),
    cipher: {
      encrypt: (plain: string) => Buffer.from(`enc:${plain}`),
      decrypt: (bytes: Buffer) => {
        const text = bytes.toString();
        if (!text.startsWith("enc:")) throw new Error("cannot decrypt");
        return text.slice(4);
      },
    } as never,
    remoteServers: {
      setThisComputerServers: (serverIds: readonly string[]) => log({ setThisComputerServers: [...serverIds] }),
      setRegisteredThisComputerServers: (serverIds: readonly string[]) =>
        log({ setRegisteredThisComputerServers: [...serverIds] }),
      attachLocalServer: (input: unknown) =>
        Effect.suspend(() => {
          log({ attach: input });
          if ((config.attachFails as number) > 0) {
            config.attachFails = (config.attachFails as number) - 1;
            return Effect.fail(failure("attach failed"));
          }
          const { serverId } = input as { serverId: string };
          return Effect.succeed({ id: serverId, thisComputer: true });
        }),
      detachLocalServer: (serverId: string, forget: boolean) => Effect.sync(() => log({ detach: [serverId, forget] })),
    } as never,
    account: {
      accountId: () => config.accountId as string | null,
      register: (input: unknown) =>
        Effect.suspend(() => {
          log({ register: input });
          return config.registerFails ? Effect.fail(failure("register failed")) : Effect.void;
        }),
      credential: (hostId: string) => {
        log({ credential: hostId });
        return `token-${hostId}`;
      },
      listMembers: (hostId: string) =>
        Effect.suspend(() => {
          log({ listMembers: hostId });
          return config.membersFail
            ? Effect.fail(failure("members failed"))
            : Effect.succeed([{ membershipId: "m1", role: "owner" }] as never);
        }),
      remove: (hostId: string) =>
        Effect.suspend(() => {
          log({ remove: hostId });
          return config.removeFails ? Effect.fail(failure("remove failed")) : Effect.void;
        }),
      apiOrigin: ORIGIN,
      requestAuthorized: (path: string, init: unknown) =>
        Effect.suspend(() => {
          log({ requestAuthorized: { path, init } });
          return config.requestFails ? Effect.fail(failure("request failed")) : Effect.succeed({ answered: path });
        }),
      downloadAuthorized: (path: string) =>
        Effect.suspend(() => {
          log({ downloadAuthorized: path });
          return config.requestFails
            ? Effect.fail(failure("download failed"))
            : Effect.succeed(new TextEncoder().encode(`bytes of ${path}`));
        }),
    },
    command: { executable: "/app/codebot", args: ["--flag"] },
    trash: async (path: string) => {
      log({ trash: path });
      await rm(path, { recursive: true, force: true });
    },
    log: {
      info: (message: string) => log({ info: message }),
      warn: (message: string, detail?: unknown) =>
        log({
          warn: [message, detail instanceof Error ? detail.message : detail === undefined ? null : (detail as object)],
        }),
    },
    platform: "darwin",
    spawn: (executable: string, args: readonly string[], options: { env?: NodeJS.ProcessEnv }) => {
      const child = new FakeChild(children.length + 1);
      children.push(child);
      const env: Record<string, string> = {};
      for (const key of ENV_KEYS) if (options.env?.[key] !== undefined) env[key] = options.env[key] as string;
      log({ spawn: { child: child.n, executable, args: [...args], env } });
      return child;
    },
  });
  const handlers: Record<string, (event: unknown, payload: unknown) => Promise<unknown>> = {};
  const group = localServerIpcHandlers({ localServers: servers }).localServers as Record<
    string,
    (channel: string) => void
  >;
  const { ipcMain } = await import("electron");
  (ipcMain.handle as ReturnType<typeof vi.fn>).mockImplementation((channel: string, handler: never) => {
    handlers[channel] = handler;
  });
  const channelOf: Record<string, string> = {
    create: "local-servers:create",
    restart: "local-servers:restart",
    delete: "local-servers:delete",
  };
  for (const [key, bind] of Object.entries(group)) bind(channelOf[key] as string);

  const pending = new Map<string, Promise<unknown>>();
  const settled = new Map<string, unknown>();
  const outcome = (promise: Promise<unknown>) =>
    promise.then(
      (value) => ({ ok: norm(value) }),
      (error: unknown) => {
        // A tagged failure keeps its words in `cause` (the IPC layer shows those).
        const cause = (error as { cause?: unknown }).cause;
        if (cause instanceof Error && !(error instanceof Error && error.message)) return { error: cause.message };
        return { error: error instanceof Error ? error.message : String(error) };
      },
    );
  const settle = async () => {
    for (let round = 0; round < 8; round += 1) {
      await new Promise((resolve) => realSetTimeout(resolve, 5));
      for (let tick = 0; tick < 10; tick += 1) await new Promise((resolve) => setImmediate(resolve));
    }
  };
  const effectOf = (value: unknown) => Effect.runPromise(value as Effect.Effect<unknown, unknown>);
  const recorded: unknown[] = [];
  let fileBefore: string | null = null;

  for (const step of steps) {
    effects.length = 0;
    let result: unknown;
    const run = (promise: Promise<unknown>) => {
      const watched = outcome(promise);
      if (typeof step.async === "string") {
        pending.set(step.async, watched);
        void watched.then((value) => settled.set(step.async as string, value));
        return undefined;
      }
      return watched;
    };
    switch (step.op) {
      case "account":
        config.accountId = step.id;
        break;
      case "config":
        config[step.key as string] = step.value;
        break;
      case "writeFile":
        await writeFile(join(root, "codebot-local-servers-v1.json"), step.contents as string);
        break;
      case "load":
        result = await run(effectOf(servers.load()));
        break;
      case "initialize":
        result = await run(effectOf(servers.initialize()));
        break;
      case "accountChanged":
        result = await run(effectOf(servers.accountChanged()));
        break;
      case "create":
        result = await run(effectOf(servers.create(step.name as string, (step.from as never) ?? "desktop")));
        break;
      case "restart":
        result = await run(effectOf(servers.restart(step.serverId as string)));
        break;
      case "delete":
        result = await run(effectOf(servers.delete(step.serverId as string, (step.from as never) ?? "desktop")));
        break;
      case "startStopped":
        result = await run(effectOf(servers.startStopped(step.serverId as string)));
        break;
      case "stop":
        result = await run(effectOf(servers.stop()));
        break;
      case "ipc": {
        const handler = handlers[step.channel as string] as never as Function;
        const event = {
          sender: { id: 7, on: () => {}, once: () => {} },
          senderFrame: { url: "codebot-app://app/index.html" },
        };
        result = await run(Promise.resolve().then(() => handler(event, step.payload)));
        break;
      }
      case "sendMembers":
        servers.sendMembers(step.serverId as string);
        break;
      case "list":
        result = norm(servers.list());
        break;
      case "working":
        result = norm(servers.workingAgents());
        break;
      case "pids":
        result = [...servers.pids()];
        break;
      case "line":
        if (!children[(step.child as number) - 1])
          throw new Error(
            `no child ${step.child} in ${name}: ${JSON.stringify(recorded.slice(-3))} ${JSON.stringify([...settled])}`,
          );
        (children[(step.child as number) - 1] as FakeChild).out.write(`${step.line as string}\n`);
        break;
      case "exit":
        (children[(step.child as number) - 1] as FakeChild).finish(
          (step.code as number | null) ?? null,
          (step.signal as string | null) ?? null,
        );
        break;
      case "advance":
        await vi.advanceTimersByTimeAsync(step.ms as number);
        break;
      case "await": {
        await settle();
        const value = await pending.get(step.name as string);
        result = value;
        break;
      }
      default:
        throw new Error(`unknown op ${step.op}`);
    }
    await settle();
    const file = await readFile(join(root, "codebot-local-servers-v1.json"), "utf8").catch(() => null);
    const entry: Record<string, unknown> = { step, effects: [...effects] };
    if (result !== undefined) entry.result = result;
    if (file !== fileBefore) entry.file = file === null ? null : norm(file);
    fileBefore = file;
    const listing = (await readdir(root)).filter((n) => n.startsWith("codebot-local-servers-v1.json.corrupt-"));
    if (listing.length) entry.corrupt = listing.length;
    recorded.push(entry);
  }
  await effectOf(servers.stop());
  vi.useRealTimers();
  await rm(root, { recursive: true, force: true });
  return { name, steps: recorded };
}

const READY = (serverId: string, fingerprint = "fp-1", extra: Record<string, unknown> = {}) =>
  `CODEBOT_LOCAL_SERVER_READY ${JSON.stringify({
    serverId,
    serverName: "Design studio",
    apiUrl: "http://127.0.0.1:45123",
    fingerprint,
    publicKey: `pk-${fingerprint}`,
    ownerMemberId: "owner-1",
    ...extra,
  })}`;
const MARKET = (request: Record<string, unknown>) =>
  `CODEBOT_LOCAL_SERVER_REQUEST marketplace ${JSON.stringify(request)}`;
const AGENT = {
  id: "agent-1",
  name: "Ada",
  title: "Helper",
  description: "",
  notifications: true,
  model: "claude-sonnet-4-5",
  reasoningEffort: "medium",
  provider: "claude",
  avatarUrl: "file:///x.png",
  threadId: null,
  workspacePath: "/w",
  preview: "",
  updatedAt: null,
  avatarSeed: "seed",
  avatarHue: null,
};
const started = (serverId = "host-1", fingerprint = "fp-1"): Step[] => [
  { op: "create", name: "Design studio", async: "c1" },
  { op: "line", child: 1, line: READY(serverId, fingerprint) },
  { op: "await", name: "c1" },
];

const scenarios: Record<string, Step[]> = {
  "create, relays, delete": [
    { op: "load" },
    { op: "account", id: "user-1" },
    ...started(),
    { op: "list" },
    { op: "pids" },
    { op: "line", child: 1, line: "CODEBOT_LOCAL_SERVER_REQUEST members" },
    { op: "config", key: "membersFail", value: true },
    { op: "line", child: 1, line: "CODEBOT_LOCAL_SERVER_REQUEST members" },
    {
      op: "line",
      child: 1,
      line: MARKET({ id: "r1", method: "GET", path: "/v1/marketplace/agents/a1/listing", download: false }),
    },
    { op: "line", child: 1, line: MARKET({ id: "r2", method: "GET", path: "/v1/skills/mine", download: false }) },
    {
      op: "line",
      child: 1,
      line: MARKET({ id: "r3", method: "GET", path: "/v1/skills/s1/content?v=2", download: true }),
    },
    {
      op: "line",
      child: 1,
      line: MARKET({
        id: "r4",
        method: "POST",
        path: "/v1/skills/s1/install",
        download: false,
        body: '{"receiptId":"rc1","x":1}',
      }),
    },
    {
      op: "line",
      child: 1,
      line: MARKET({
        id: "r5",
        method: "POST",
        path: "/v2/slack/authorize",
        download: false,
        body: '{"hostId":"HOST-1","hostNonce":"n","hostPublicKey":"k"}',
      }),
    },
    {
      op: "line",
      child: 1,
      line: MARKET({ id: "r6", method: "GET", path: "https://evil.test/v1/skills/s1", download: false }),
    },
    { op: "line", child: 1, line: MARKET({ id: "r7", method: "GET", path: "/v1/skills/a%2Fb", download: false }) },
    { op: "config", key: "requestFails", value: true },
    {
      op: "line",
      child: 1,
      line: MARKET({ id: "r8", method: "GET", path: "/v1/agent-templates/t1", download: false }),
    },
    { op: "line", child: 1, line: `CODEBOT_LOCAL_SERVER_WORKING ${JSON.stringify([AGENT, { id: "bad" }])}` },
    { op: "line", child: 1, line: "CODEBOT_LOCAL_SERVER_WORKING {}" },
    { op: "working" },
    { op: "ipc", channel: "local-servers:delete", payload: "host-1" },
    { op: "list" },
  ],
  inputs: [
    { op: "load" },
    { op: "ipc", channel: "local-servers:create", payload: "" },
    { op: "ipc", channel: "local-servers:create", payload: "   " },
    { op: "ipc", channel: "local-servers:create", payload: 5 },
    { op: "ipc", channel: "local-servers:create", payload: "x".repeat(33) },
    { op: "ipc", channel: "local-servers:create", payload: "abc" },
    { op: "ipc", channel: "local-servers:create", payload: "!!!!!!!" },
    { op: "ipc", channel: "local-servers:restart", payload: "host-x" },
    { op: "ipc", channel: "local-servers:delete", payload: "h".repeat(129) },
    { op: "ipc", channel: "local-servers:delete", payload: null },
  ],
  "ready timeout": [
    { op: "load" },
    { op: "create", name: "  Studio two  ", async: "c1" },
    { op: "line", child: 1, line: 'CODEBOT_LOCAL_SERVER_READY {"serverId":1}' },
    { op: "line", child: 1, line: READY("host-1", "fp-1", { apiUrl: "https://example.test" }) },
    { op: "advance", ms: 89_000 },
    { op: "advance", ms: 1_000 },
    { op: "await", name: "c1" },
  ],
  "restarts after stops": [
    { op: "load" },
    ...started(),
    { op: "exit", child: 1, code: 1, signal: null },
    { op: "advance", ms: 5_000 },
    { op: "line", child: 2, line: READY("host-1") },
    { op: "exit", child: 2, code: null, signal: "SIGSEGV" },
    { op: "advance", ms: 5_000 },
    { op: "line", child: 3, line: READY("host-1") },
    { op: "exit", child: 3, code: 2, signal: null },
    { op: "advance", ms: 5_000 },
    { op: "line", child: 4, line: READY("host-1") },
    { op: "exit", child: 4, code: 3, signal: null },
    { op: "advance", ms: 5_000 },
    { op: "startStopped", serverId: "host-1", async: "s1" },
    { op: "line", child: 5, line: READY("host-1") },
    { op: "await", name: "s1" },
    { op: "startStopped", serverId: "host-1" },
    { op: "startStopped", serverId: "host-9" },
  ],
  "identity and stubborn child": [
    { op: "load" },
    ...started(),
    { op: "config", key: "termExits", value: false },
    { op: "restart", serverId: "host-1", async: "r1" },
    { op: "advance", ms: 5_999 },
    { op: "advance", ms: 1 },
    { op: "line", child: 2, line: READY("host-1", "fp-2") },
    { op: "advance", ms: 6_000 },
    { op: "await", name: "r1" },
    { op: "config", key: "termExits", value: true },
    { op: "config", key: "attachFails", value: 1 },
    { op: "ipc", channel: "local-servers:restart", payload: "host-1", async: "r2" },
    { op: "line", child: 3, line: READY("host-1") },
    { op: "await", name: "r2" },
  ],
  "account changes": [
    { op: "load" },
    { op: "account", id: "user-1" },
    ...started(),
    { op: "account", id: "user-2" },
    { op: "accountChanged" },
    { op: "config", key: "registerFails", value: true },
    { op: "account", id: "user-3" },
    { op: "accountChanged" },
    { op: "config", key: "registerFails", value: false },
    { op: "account", id: null },
    { op: "accountChanged" },
    { op: "sendMembers", serverId: "host-1" },
  ],
  "stored list and initialize": [
    {
      op: "writeFile",
      contents: `﻿${JSON.stringify({
        version: 1,
        servers: [
          {
            id: uuidFor(7),
            name: "Old one",
            createdAt: "2025-01-01T00:00:00.000Z",
            encryptedSecret: Buffer.from("enc:old-secret").toString("base64"),
            serverId: "host-7",
            fingerprint: "fp-1",
            publicKey: "pk-fp-1",
            extra: true,
          },
          {
            id: uuidFor(8),
            name: "Fresh one",
            createdAt: "2025-01-02T00:00:00.000Z",
            encryptedSecret: Buffer.from("bad").toString("base64"),
            serverId: null,
            fingerprint: null,
            publicKey: null,
          },
        ],
        removedHostIds: ["gone-1", "gone-2"],
      })}`,
    },
    { op: "load" },
    { op: "list" },
    { op: "initialize" },
    { op: "line", child: 1, line: READY("host-7") },
    { op: "advance", ms: 5_000 },
    { op: "config", key: "removeFails", value: true },
    { op: "account", id: "user-1" },
    { op: "accountChanged" },
    { op: "config", key: "removeFails", value: false },
    { op: "accountChanged" },
    { op: "list" },
    { op: "stop" },
    { op: "create", name: "After stop" },
  ],
  "damaged, newer and full lists": [
    { op: "writeFile", contents: "\u0000 \n" },
    { op: "load" },
    { op: "writeFile", contents: JSON.stringify({ version: 2, servers: [] }) },
    { op: "load" },
    { op: "create", name: "Design studio" },
  ],
  limit: [
    {
      op: "writeFile",
      contents: JSON.stringify({
        version: 1,
        servers: [1, 2, 3, 4, 5].map((n) => ({
          id: uuidFor(10 + n),
          name: `S${n}`,
          createdAt: "x",
          encryptedSecret: "",
          serverId: null,
          fingerprint: null,
          publicKey: null,
        })),
      }),
    },
    { op: "load" },
    { op: "ipc", channel: "local-servers:create", payload: "Design studio" },
  ],
  "delete from a device": [
    { op: "load" },
    { op: "account", id: "user-1" },
    ...started(),
    { op: "config", key: "removeFails", value: true },
    { op: "delete", serverId: "host-1", from: "device" },
    { op: "config", key: "removeFails", value: false },
    { op: "delete", serverId: "host-1", from: "device" },
    { op: "delete", serverId: "host-1", from: "device" },
  ],
  "invalid file": [
    { op: "writeFile", contents: "{not json" },
    { op: "load" },
    {
      op: "writeFile",
      contents: JSON.stringify({
        version: 1,
        servers: [
          {
            id: "NOT-A-UUID",
            name: "x",
            createdAt: "x",
            encryptedSecret: "",
            serverId: null,
            fingerprint: null,
            publicKey: null,
          },
        ],
      }),
    },
    { op: "load" },
  ],
};

const results: unknown[] = [];

it("records LocalServers", async () => {
  for (const [name, steps] of Object.entries(scenarios)) results.push(await runScenario(name, steps));
  expect(results.length).toBe(Object.keys(scenarios).length);
});

afterAll(async () => {
  const target = new URL("../tests/fixtures/local-servers.json", import.meta.url);
  await writeFile(target, `${JSON.stringify({ start: START, scenarios: results }, null, 1)}\n`);
});
