import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { EventEmitter } from "node:events";
import { existsSync, mkdirSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import type { MessagingConnection, WhatsAppLinkState } from "@codebot/contracts/ipc";
import type {
  AnyMessageContent,
  BaileysEventMap,
  MiscMessageGenerationOptions,
  UserFacingSocketConfig,
  WAMessage,
} from "@codebot/whatsapp/baileys";
import { Boom } from "@hapi/boom";
import { gc, plugin } from "bun";
import { Effect } from "effect";
import electronConfig from "../electron.vite.config";
import type { AgentBrowserHost } from "../src/backend/agent/turn-lifecycle";
import type { MessagingCredentials } from "../src/backend/messaging/messaging-service";
import type { WhatsAppLibrary } from "../src/backend/messaging/whatsapp/whatsapp-runtime";
import type { WhatsAppSocket } from "../src/backend/messaging/whatsapp/whatsapp-session";

const ROOT = resolve(import.meta.dirname, "..");
const OUT = join(ROOT, ".codebot-build/whatsapp-off-by-default-e2e");
const REPORT = join(OUT, "report.json");
const PACKAGE = join(ROOT, "packages/whatsapp/");
const CONNECTOR = join(ROOT, "src/backend/messaging/whatsapp/");
const LIBRARY = join(CONNECTOR, "whatsapp-library.ts");
const STATIC_CONNECTOR = new Set([
  "whatsapp-connect.ts",
  "whatsapp-driver.ts",
  "whatsapp-number.ts",
  "whatsapp-orchestrator.ts",
  "whatsapp-runtime.ts",
  "whatsapp-senders.ts",
]);
const PROBE = "--probe";
const OWNER = "48600100200";
const FRIEND = "48600100300";
const MESSAGE_ACK = "CB:ack,class:message";

function lazyCode(path: string): boolean {
  if (path.startsWith(PACKAGE)) return true;
  return path.startsWith(CONNECTOR) && !STATIC_CONNECTOR.has(path.slice(CONNECTOR.length));
}

const loadedCode = new Set<string>();
plugin({
  name: "whatsapp-off-by-default-e2e",
  setup(build) {
    build.onLoad({ filter: /[\\/](?:packages|messaging)[\\/]whatsapp[\\/].*\.[jt]s$/ }, ({ path }) => {
      if (lazyCode(path)) loadedCode.add(path);
      return { contents: readFileSync(path, "utf8"), loader: path.endsWith("ts") ? "ts" : "js" };
    });
  },
});

const { AgentService } = await import("../src/backend/agent-service");
const { AgentStore } = await import("../src/backend/agent-store");
const { CodeBotDatabase } = await import("../src/backend/codebot-database");
const { runCauseEffect } = await import("../src/backend/effect-boundary");
const { MailboxStore } = await import("../src/backend/mailbox-store");
const { MessagingService } = await import("../src/backend/messaging/messaging-service");
const { whatsAppDriver } = await import("../src/backend/messaging/whatsapp/whatsapp-driver");
const { WhatsAppRuntime } = await import("../src/backend/messaging/whatsapp/whatsapp-runtime");
const { SidebarLayoutStore } = await import("../src/backend/sidebar-layout-store");

class FakeSocket implements WhatsAppSocket {
  readonly #events = new EventEmitter();
  readonly #ws = new EventEmitter();
  readonly #config: UserFacingSocketConfig;
  ended = false;
  user: { id: string } | undefined;
  readonly ev = {
    on: <T extends keyof BaileysEventMap>(event: T, listener: (arg: BaileysEventMap[T]) => void) => {
      this.#events.on(event, listener);
    },
  };
  readonly ws: WhatsAppSocket["ws"] = this.#ws;
  readonly signalRepository = { lidMapping: { getPNForLID: async () => null, getLIDForPN: async () => null } };

  constructor(config: UserFacingSocketConfig) {
    this.#config = config;
  }

  #emit<T extends keyof BaileysEventMap>(event: T, arg: BaileysEventMap[T]): void {
    if (this.ended) return;
    this.#ws.emit("frame");
    this.#events.emit(event, arg);
  }

  boot(): void {
    const me = this.#config.auth.creds.me;
    if (me?.id) {
      this.user = { id: me.id };
      this.#emit("connection.update", { connection: "open" });
    } else this.#emit("connection.update", { qr: "2@fake-qr" });
  }

  scan(): void {
    this.#emit("creds.update", { me: { id: `${OWNER}:5@s.whatsapp.net`, name: "Ana" } });
    this.#emit("connection.update", {
      connection: "close",
      lastDisconnect: { error: new Boom("closed", { statusCode: 515 }), date: new Date() },
    });
  }

  async sendMessage(
    jid: string,
    _content: AnyMessageContent,
    options?: MiscMessageGenerationOptions,
  ): Promise<WAMessage> {
    const id = options?.messageId ?? "SENT";
    setTimeout(() => this.#ws.emit(MESSAGE_ACK, { attrs: { id } }), 0);
    return { key: { remoteJid: jid, id, fromMe: true }, message: {} };
  }

  async requestPairingCode(): Promise<string> {
    return "ABCD1234";
  }

  async logout(): Promise<void> {}

  end(): void {
    this.ended = true;
  }

  async groupFetchAllParticipating() {
    return {};
  }

  async groupMetadata(id: string) {
    return { id, owner: undefined, subject: "Team", participants: [] };
  }

  async onWhatsApp(...numbers: string[]) {
    return numbers.map((number) => ({ jid: `${number}@s.whatsapp.net`, exists: true }));
  }

  async updateMediaMessage(message: WAMessage): Promise<WAMessage> {
    return message;
  }
}

const unused = () => Effect.die(new Error("Not used by this check."));
const browser: AgentBrowserHost = {
  listTabs: () => [],
  toolCanUseTab: () => false,
  beginTakeover: unused,
  endTakeover: () => {},
  userControlTabFor: () => null,
  awaitUserControlRelease: unused,
  resolveUploadTarget: unused,
  handleDynamicTool: unused,
  onChanged: () => () => {},
  onControlChanged: () => () => {},
  onDocumentChanged: () => () => {},
  clearControls: () => {},
  endControl: () => {},
  close: () => Effect.void,
  clearAgentSession: () => Effect.void,
  shareTab: () => undefined,
  unshareThread: () => undefined,
  agentTab: () => null,
};

type CredentialValues = Record<string, Record<string, string>>;

class MemoryCredentials implements MessagingCredentials {
  readonly values: Map<string, Record<string, string>>;

  constructor(saved: CredentialValues = {}) {
    this.values = new Map(Object.entries(saved));
  }

  keys = () => [...this.values.keys()];
  status = (connectionId: string) => (this.values.has(connectionId) ? ("saved" as const) : ("missing" as const));
  get = (connectionId: string) => this.values.get(connectionId) ?? null;
  set = (connectionId: string, value: Record<string, string>) =>
    Effect.sync(() => void this.values.set(connectionId, value));
  clear = (connectionId: string) => Effect.sync(() => void this.values.delete(connectionId));
  retain = (connectionIds: ReadonlySet<string>) =>
    Effect.sync(() => {
      for (const key of this.values.keys()) if (!connectionIds.has(key)) this.values.delete(key);
    });
}

type Import = () => Promise<WhatsAppLibrary>;

interface BootOptions {
  root: string;
  credentials: MemoryCredentials;
  importLibrary?: (real: Import) => Promise<WhatsAppLibrary>;
}

function bootServices({ root, credentials, importLibrary }: BootOptions) {
  const userData = join(root, "user-data");
  const sockets: FakeSocket[] = [];
  const imports = { count: 0 };
  const real: Import = () => import("../src/backend/messaging/whatsapp/whatsapp-library");
  const database = new CodeBotDatabase(userData);
  const store = new AgentStore(userData, join(root, "home"), database);
  const mailbox = new MailboxStore(userData, store.sharedRoot, store.database);
  const sidebar = new SidebarLayoutStore(join(userData, "sidebar-layout.json"));
  const agents = new AgentService({ store, mailbox, browser, sidebarLayout: sidebar });
  const runtime = new WhatsAppRuntime({
    root: join(userData, "whatsapp"),
    createSocket: (config) => {
      const socket = new FakeSocket(config);
      sockets.push(socket);
      queueMicrotask(() => socket.boot());
      return socket;
    },
    makeSignalRepository: () => {
      throw new Error("Not used by the fake socket.");
    },
    importLibrary: () => {
      imports.count += 1;
      return importLibrary ? importLibrary(real) : real();
    },
    fetchVersion: async () => null,
  });
  const messaging = new MessagingService({
    threads: agents.messaging,
    agents: {
      listAgents: () => agents.listAgents(),
      respondToApproval: (input) => agents.respondToApproval(input),
      approvalExecutionThreadId: (requestId) => agents.approvalExecutionThreadId(requestId),
      onEvent: () => () => {},
      createAgentProfile: (input) => agents.createAgentProfile(input),
      createMemory: (input) => agents.createMemory(input),
      ensureDeletable: (agentId) => agents.ensureAgentDeletable(agentId),
      deleteAgent: (agentId) => agents.deleteAgent(agentId),
      sidebarChatIds: () => agents.sidebarChatIds(),
    },
    credentials,
    drivers: [whatsAppDriver({ runtime })],
    downloadsRoot: join(userData, "messaging-downloads"),
    whatsapp: runtime,
    sidebar,
  });
  return { agents, database, imports, mailbox, messaging, runtime, sidebar, sockets, store };
}

type Services = ReturnType<typeof bootServices> & { started: Promise<void> };

async function boot<T>(options: BootOptions, use: (services: Services) => Promise<T>): Promise<T> {
  const services = bootServices(options);
  await runCauseEffect(services.sidebar.initialize());
  await runCauseEffect(services.store.initialize());
  await runCauseEffect(services.mailbox.initialize());
  const started = runCauseEffect(services.messaging.start());
  try {
    return await use({ ...services, started });
  } finally {
    await runCauseEffect(services.messaging.stop());
    await runCauseEffect(services.agents.stop());
    services.database.close();
    gc(true);
  }
}

async function until<T>(read: () => T | null | undefined | false, label: string, timeoutMs = 10_000): Promise<T> {
  const deadline = Date.now() + timeoutMs;
  for (;;) {
    const value = read();
    if (value) return value;
    if (Date.now() > deadline) throw new Error(`Timed out: ${label}.`);
    await new Promise((resume) => setTimeout(resume, 25));
  }
}

function connection({ messaging }: Services): MessagingConnection | undefined {
  return messaging.whatsappOverview().connections.find((candidate) => candidate.workspaceId === OWNER);
}

function connected(services: Services): Promise<MessagingConnection> {
  return until(() => {
    const current = connection(services);
    return current?.state === "connected" && current;
  }, "connected");
}

function storeFiles(root: string): string[] {
  const folder = join(root, "user-data/whatsapp");
  return existsSync(folder) ? readdirSync(folder).sort() : [];
}

function storeDatabases(root: string): string[] {
  return storeFiles(root).filter((file) => file.endsWith(".db"));
}

async function placesText({ agents }: Services): Promise<string> {
  const listed = await runCauseEffect(
    agents.messaging.outboundTool(
      "agent-e2e",
      { threadId: "thread-e2e", turnId: "turn-e2e" },
      "messaging_list_places",
      {},
      () => Effect.succeed([]),
    ),
  );
  return listed.contentItems[0]?.text ?? "";
}

function waitingLink({ messaging }: Services): Promise<WhatsAppLinkState> {
  return until(() => {
    const state = messaging.whatsappLinkState();
    return state.qr !== null && state;
  }, "a QR code");
}

async function link(services: Services): Promise<MessagingConnection> {
  await runCauseEffect(services.messaging.startWhatsAppLink({ method: "qr", phoneNumber: null, ownNumber: true }));
  await waitingLink(services);
  services.sockets.at(-1)?.scan();
  await until(() => services.messaging.whatsappLinkState().status === "linked", "the link");
  return connected(services);
}

function gate() {
  let open = () => {};
  const opened = new Promise<void>((done) => {
    open = done;
  });
  return {
    open,
    importLibrary: async (real: Import) => {
      await opened;
      return real();
    },
  };
}

interface Probe {
  loaded: string[];
  imports: number;
  sockets: number;
  state: string | null;
}

async function probe(root: string): Promise<Probe> {
  const credentials = new MemoryCredentials(JSON.parse(readFileSync(join(root, "credentials.json"), "utf8")));
  return boot({ root, credentials }, async (services) => {
    await services.started;
    const loadsAtStart = [...loadedCode];
    if (connection(services)?.enabled) await connected(services);
    return {
      loaded: loadsAtStart.map((path) => path.slice(ROOT.length + 1)),
      imports: services.imports.count,
      sockets: services.sockets.length,
      state: connection(services)?.state ?? null,
    };
  });
}

if (process.argv[2] === PROBE) {
  const root = process.argv[3] ?? "";
  writeFileSync(join(root, "probe.json"), JSON.stringify(await probe(root)));
  process.exit(0);
}

function freshStart(root: string, credentials: MemoryCredentials): Probe {
  writeFileSync(join(root, "credentials.json"), JSON.stringify(Object.fromEntries(credentials.values)));
  const run = spawnSync(process.execPath, [import.meta.path, PROBE, root], { encoding: "utf8", timeout: 120_000 });
  assert.equal(run.status, 0, run.stderr.slice(-2_000));
  return JSON.parse(readFileSync(join(root, "probe.json"), "utf8"));
}

interface Graph {
  files: Set<string>;
  libraryImporters: string[];
}

function mainGraph(followLibrary: boolean): Graph {
  const input = "main" in electronConfig ? electronConfig.main?.build?.rollupOptions?.input : undefined;
  assert.ok(input && typeof input === "object" && !Array.isArray(input), "The main build has no entries.");
  const transpilers = { ts: new Bun.Transpiler({ loader: "ts" }), tsx: new Bun.Transpiler({ loader: "tsx" }) };
  const files = new Set<string>();
  const libraryImporters: string[] = [];
  const queue: string[] = Object.values(input);
  for (let file = queue.pop(); file !== undefined; file = queue.pop()) {
    if (files.has(file)) continue;
    files.add(file);
    if (!/\.tsx?$/.test(file)) continue;
    const imports = transpilers[file.endsWith("x") ? "tsx" : "ts"].scanImports(readFileSync(file, "utf8"));
    for (const { kind, path } of imports) {
      if (!path.startsWith(".") && !path.startsWith("@codebot/")) continue;
      const target = Bun.resolveSync(path, dirname(file));
      if (target === LIBRARY && !followLibrary) {
        libraryImporters.push(`${kind} ${file.slice(ROOT.length + 1)}`);
        if (kind === "dynamic-import") continue;
      }
      queue.push(target);
    }
  }
  return { files, libraryImporters };
}

interface Step {
  name: string;
  passed: boolean;
  detail?: unknown;
  error?: string;
}

const report: { steps: Step[]; passed: boolean; unverified: string[] } = {
  steps: [],
  passed: false,
  unverified: [
    "The real WhatsApp servers: a fake socket stands in for the Baileys socket. The library that loads is the real one.",
    "The bundled chunks of the packaged app: the import guard reads the source imports of the main entries.",
  ],
};

async function step(name: string, run: () => Promise<unknown>): Promise<void> {
  const entry: Step = { name, passed: false };
  report.steps.push(entry);
  try {
    entry.detail = await run();
    entry.passed = true;
  } catch (error) {
    entry.error = error instanceof Error ? error.message : String(error);
    throw error;
  }
}

const root = await mkdtemp(join(tmpdir(), "codebot-whatsapp-off-"));
const credentials = new MemoryCredentials();

try {
  await step("import guard: the main entries reach the WhatsApp library only with one dynamic import", async () => {
    const off = mainGraph(false);
    assert.ok(off.files.size > 500, "The import walk is too short.");
    assert.deepEqual(off.libraryImporters, ["dynamic-import src/backend/messaging/whatsapp/whatsapp-runtime.ts"]);
    assert.deepEqual([...off.files].filter(lazyCode), []);
    const on = [...mainGraph(true).files].filter(lazyCode);
    assert.ok(
      on.includes(LIBRARY) && on.some((file) => file.includes("/vendor/baileys/")),
      "The guard sees no library.",
    );
    return { files: off.files.size, lazyFilesBehindTheImport: on.length };
  });

  await step("default off: a start loads no WhatsApp code and runs nothing", async () => {
    await boot({ root, credentials }, async (services) => {
      await services.started;
      const { messaging } = services;
      messaging.resume();
      await runCauseEffect(messaging.cancelWhatsAppLink());
      assert.deepEqual(messaging.whatsappOverview(), { connections: [], accounts: [] });
      assert.equal(messaging.whatsappLinkState().status, "idle");
      assert.equal(messaging.hasLiveConnection(), false);
      assert.deepEqual(services.agents.listAgents(), []);
      assert.equal(services.imports.count, 0);
      assert.equal(services.sockets.length, 0);
      const places = await placesText(services);
      assert.ok(!/whatsapp/iu.test(places), "An agent sees a WhatsApp connection.");
      await assert.rejects(runCauseEffect(messaging.listWhatsAppGroups(OWNER)));
      await assert.rejects(runCauseEffect(messaging.reconnect("whatsapp", OWNER, false)));
      assert.equal(services.imports.count, 0);
    });
    assert.deepEqual([...loadedCode], []);
    assert.deepEqual(storeFiles(root), []);
    return { loaded: loadedCode.size };
  });

  await step("a load that fails at the link shows the link error, and Try again works", async () => {
    let broken = true;
    const importLibrary = (real: Import) => (broken ? Promise.reject(new Error("The chunk is damaged.")) : real());
    await boot({ root, credentials, importLibrary }, async (services) => {
      await services.started;
      const input = { method: "qr" as const, phoneNumber: null, ownNumber: true };
      const failed = await runCauseEffect(services.messaging.startWhatsAppLink(input));
      assert.equal(failed.status, "failed");
      assert.equal(failed.error, "unavailable");
      assert.deepEqual(services.messaging.whatsappOverview().connections, []);
      assert.equal(services.sockets.length, 0);
      assert.deepEqual(storeFiles(root), []);
      assert.deepEqual([...loadedCode], []);
      broken = false;
      const again = await runCauseEffect(services.messaging.startWhatsAppLink(input));
      assert.equal(again.status, "waiting");
      await waitingLink(services);
      await runCauseEffect(services.messaging.cancelWhatsAppLink());
      assert.equal(services.messaging.whatsappLinkState().status, "idle");
    });
    assert.deepEqual(storeDatabases(root), [], "A canceled link left a store.");
    assert.ok(loadedCode.size > 0, "The link did not load the library.");
    return { loaded: loadedCode.size };
  });

  await step("a link that is canceled or started again while the code loads opens one store at most", async () => {
    const held = gate();
    await boot({ root, credentials, importLibrary: held.importLibrary }, async (services) => {
      await services.started;
      const input = { method: "qr" as const, phoneNumber: null, ownNumber: true };
      const canceled = runCauseEffect(services.messaging.startWhatsAppLink(input));
      assert.equal(services.messaging.whatsappLinkState().status, "waiting");
      await runCauseEffect(services.messaging.cancelWhatsAppLink());
      assert.equal(services.messaging.whatsappLinkState().status, "idle");
      const first = runCauseEffect(services.messaging.startWhatsAppLink(input));
      const second = runCauseEffect(services.messaging.startWhatsAppLink(input));
      held.open();
      await Promise.all([canceled, first, second]);
      await waitingLink(services);
      assert.equal(services.sockets.length, 1, "More than one link runs.");
      assert.equal(storeDatabases(root).length, 1);
    });
    assert.deepEqual(storeDatabases(root), []);
  });

  await step("a stop while the code loads for a link opens no store", async () => {
    const held = gate();
    let pending: Promise<unknown> = Promise.resolve();
    let sockets: FakeSocket[] = [];
    await boot({ root, credentials, importLibrary: held.importLibrary }, async (services) => {
      await services.started;
      sockets = services.sockets;
      pending = runCauseEffect(
        services.messaging.startWhatsAppLink({ method: "qr", phoneNumber: null, ownNumber: true }),
      );
    });
    held.open();
    await pending;
    assert.equal(sockets.length, 0);
    assert.deepEqual(storeDatabases(root), []);
  });

  await step("Link WhatsApp turns it on: the code loads once and the number connects", async () => {
    return boot({ root, credentials }, async (services) => {
      await services.started;
      assert.equal(services.imports.count, 0);
      const live = await link(services);
      assert.equal(services.imports.count, 1);
      await runCauseEffect(services.messaging.addWhatsAppSender(OWNER, { id: FRIEND, kind: "contact", name: "Ewa" }));
      const places = await placesText(services);
      assert.ok(/whatsapp/iu.test(places), "An agent does not see the linked number.");
      return { state: live.state, imports: services.imports.count };
    });
  });

  await step("a number that is already linked connects at a fresh start of the process", async () => {
    const started = freshStart(root, credentials);
    assert.equal(started.state, "connected");
    assert.equal(started.imports, 1);
    assert.ok(started.loaded.some((path) => path.includes("vendor/baileys")));
    return { ...started, loaded: started.loaded.length };
  });

  await step("a load that fails at the start shows the error state, keeps the data, and Reconnect works", async () => {
    let broken = true;
    const importLibrary = (real: Import) => (broken ? Promise.reject(new Error("The chunk is damaged.")) : real());
    const stores = storeDatabases(root);
    return boot({ root, credentials, importLibrary }, async (services) => {
      await services.started;
      const { messaging } = services;
      assert.equal(connection(services)?.state, "error");
      assert.equal(messaging.hasLiveConnection(), false);
      assert.equal(services.sockets.length, 0);
      messaging.resume();
      const account = messaging.whatsappOverview().accounts[0];
      assert.deepEqual(
        account?.allowedSenders.map((sender) => sender.id),
        [FRIEND],
      );
      assert.deepEqual(storeDatabases(root), stores);
      assert.equal(credentials.keys().length, 1);
      broken = false;
      await runCauseEffect(messaging.reconnect("whatsapp", OWNER, false));
      const live = await connected(services);
      return { stateAfterReconnect: live.state };
    });
  });

  await step("a pause or a stop while the code loads opens no connection", async () => {
    const held = gate();
    let stopped: Promise<void> = Promise.resolve();
    let sockets: FakeSocket[] = [];
    await boot({ root, credentials, importLibrary: held.importLibrary }, async (services) => {
      assert.equal(await until(() => connection(services)?.state, "the state"), "connecting");
      sockets = services.sockets;
      stopped = services.started;
    });
    held.open();
    await stopped;
    assert.equal(sockets.length, 0);
    const paused = gate();
    await boot({ root, credentials, importLibrary: paused.importLibrary }, async (services) => {
      await until(() => connection(services)?.state === "connecting", "the load");
      await runCauseEffect(services.messaging.setEnabled("whatsapp", OWNER, false));
      paused.open();
      await services.started;
      assert.equal(connection(services)?.state, "paused");
      assert.equal(services.sockets.length, 0);
    });
  });

  await step("a paused number loads nothing at a fresh start, and Resume loads and connects it", async () => {
    const started = freshStart(root, credentials);
    assert.deepEqual(started, { loaded: [], imports: 0, sockets: 0, state: "paused" });
    return boot({ root, credentials }, async (services) => {
      await services.started;
      assert.equal(services.messaging.whatsappOverview().accounts.length, 1, "The paused number lost its settings.");
      assert.equal(services.imports.count, 0);
      await runCauseEffect(services.messaging.setEnabled("whatsapp", OWNER, true));
      return { state: (await connected(services)).state };
    });
  });

  await step("a disconnect while the code loads leaves no store behind", async () => {
    const held = gate();
    await boot({ root, credentials, importLibrary: held.importLibrary }, async (services) => {
      await until(() => connection(services)?.state === "connecting", "the load");
      await runCauseEffect(services.messaging.disconnectWhatsAppNumber(OWNER));
      held.open();
      await services.started;
      assert.equal(connection(services), undefined);
      assert.equal(services.sockets.length, 0);
    });
    assert.deepEqual(storeFiles(root), []);
  });

  await step(
    "off again: after the last number is disconnected, a fresh start loads nothing and runs nothing",
    async () => {
      await boot({ root, credentials }, async (services) => {
        await services.started;
        await link(services);
        const senders = services.messaging.whatsappOverview().accounts[0]?.allowedSenders ?? [];
        assert.deepEqual(
          senders.map((sender) => sender.id),
          [FRIEND],
          "A new link of the number lost its allowed senders.",
        );
        await runCauseEffect(services.messaging.disconnectWhatsAppNumber(OWNER));
        assert.equal(connection(services), undefined);
        assert.ok(services.sockets.every((socket) => socket.ended));
      });
      const started = freshStart(root, credentials);
      assert.deepEqual(started, { loaded: [], imports: 0, sockets: 0, state: null });
      assert.deepEqual(storeFiles(root), []);
      return started;
    },
  );

  report.passed = true;
} finally {
  mkdirSync(OUT, { recursive: true });
  writeFileSync(REPORT, `${JSON.stringify(report, null, 2)}\n`);
  await rm(root, { recursive: true, force: true });
}
process.stdout.write(`WhatsApp off by default check passed. Report: ${REPORT}\n`);
process.exit(0);
