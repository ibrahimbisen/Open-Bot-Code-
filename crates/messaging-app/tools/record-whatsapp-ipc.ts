// biome-ignore-all lint: fixture recorder script, run by hand with bun; it feeds loose values to the code under test.
// Records tests/fixtures/whatsapp-ipc.json from the REAL Electron handlers of the 32 WhatsApp channels
// (src/main/ipc/messaging-handlers.ts, through src/main/trusted-ipc.ts) over the REAL TypeScript MessagingService
// and WhatsAppConnect. Fakes: the messaging store (the ordering of the SQL store), the history store, the credentials,
// the agents, the WhatsApp runtime (no device store opens; it keeps the store and files it was given) and the remote
// servers (canned answers per route, the decoder applied as RemoteServerClient does).
// Each step keeps the answer (or the error's name and message, as the renderer gets them) and a snapshot of the state
// after it. src/whatsapp/tests.rs replays the same steps against the Rust channels.
//   ~/Developer/heavy-lock.sh ~/.bun/bin/bun --preload ./crates/messaging-app/tools/record-whatsapp-stub.ts \
//     crates/messaging-app/tools/record-whatsapp-ipc.ts
//   ~/Developer/heavy-lock.sh ./node_modules/.bin/biome format --write crates/messaging-app/tests/fixtures/whatsapp-ipc.json
import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { IPC_ENDPOINTS } from "@codebot/contracts/ipc";
import { sourceText } from "@codebot/i18n/source";
import { Effect } from "effect";
import { MessagingService } from "../../../src/backend/messaging/messaging-service";
import { messagingIpcHandlers } from "../../../src/main/ipc/messaging-handlers";
import { RemoteProtocolError, RemoteRequestError } from "../../../src/main/remote-server-errors";
import { RemoteWorkflowError } from "../../../src/main/remote-service-effects";

type Json = any;

const out = join(dirname(fileURLToPath(import.meta.url)), "..", "tests", "fixtures");
mkdirSync(out, { recursive: true });
delete process.env.ELECTRON_RENDERER_URL;

const handlers = (globalThis as Json).__whatsappIpc as Map<string, (event: unknown, payload: unknown) => unknown>;
const EVENT = { senderFrame: { url: "codebot-app://app/index.html" } };
const ISO = /\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d\.\d{3}Z/g;

const CHANNELS = Object.fromEntries(
  Object.entries(IPC_ENDPOINTS.messaging as Record<string, { kind: string; channel: string }>)
    .filter(([, endpoint]) => endpoint.kind === "request")
    .map(([name, endpoint]) => [endpoint.channel, name]),
);
const WHATSAPP = Object.keys(CHANNELS).filter((channel) => channel.includes("whatsapp"));
if (WHATSAPP.length !== 32) throw new Error(`expected 32 WhatsApp channels, got ${WHATSAPP.length}`);

interface Setup {
  whatsapp?: boolean;
  connections?: Json[];
  credentials?: Record<string, Record<string, string>>;
  senders?: Record<string, Json[]>;
  agents?: string[];
  stores?: string[];
  files?: string[];
  remote?: { capabilities?: string[]; answers?: Record<string, Json> };
}

/** One environment: the fakes, the service and the registered handlers. */
function environment(setup: Setup) {
  handlers.clear();
  let clock = 0;
  const records: Json[] = (setup.connections ?? []).map((record) => ({
    botUserId: null,
    appId: null,
    orchestratorAgentId: null,
    lastErrorCode: null,
    enabled: true,
    ...record,
  }));
  const senders: Json[] = [];
  for (const [connectionId, list] of Object.entries(setup.senders ?? {}))
    for (const sender of list) senders.push({ connectionId, readOnly: false, ...sender, at: ++clock });
  const store = {
    connections: () => records.map((record) => ({ ...record })),
    connection: (id: string) => {
      const record = records.find((candidate) => candidate.connectionId === id);
      return record ? { ...record } : null;
    },
    connectionForWorkspace: (platform: string, workspaceId: string) => {
      const record = records.find(
        (candidate) => candidate.platform === platform && candidate.workspaceId === workspaceId,
      );
      return record ? { ...record } : null;
    },
    ensureConnection: () => {
      throw new Error("unused: ensureConnection");
    },
    updateConnection: (id: string, changes: Json) => {
      const record = records.find((candidate) => candidate.connectionId === id);
      if (record) Object.assign(record, changes);
    },
    allowedSenders: (connectionId: string) =>
      senders
        .filter((sender) => sender.connectionId === connectionId)
        .sort(
          (a, b) =>
            a.at - b.at || (a.name < b.name ? -1 : a.name > b.name ? 1 : a.id < b.id ? -1 : a.id > b.id ? 1 : 0),
        )
        .map(({ id, kind, name, readOnly }) => ({ id, kind, name, readOnly })),
    addAllowedSender: (connectionId: string, sender: Json) => {
      const existing = senders.find(
        (candidate) => candidate.connectionId === connectionId && candidate.id === sender.id,
      );
      if (existing) existing.name = sender.name;
      else
        senders.push({
          connectionId,
          id: sender.id,
          kind: sender.kind,
          name: sender.name,
          readOnly: false,
          at: ++clock,
        });
    },
    removeAllowedSender: (connectionId: string, senderId: string) => {
      const index = senders.findIndex(
        (candidate) => candidate.connectionId === connectionId && candidate.id === senderId,
      );
      if (index >= 0) senders.splice(index, 1);
    },
    setAllowedSenderReadOnly: (connectionId: string, senderId: string, readOnly: boolean) => {
      const sender = senders.find((candidate) => candidate.connectionId === connectionId && candidate.id === senderId);
      if (!sender) return false;
      sender.readOnly = readOnly;
      return true;
    },
    allowedRoles: () => [],
  };
  const forgotten: string[] = [];
  const history = {
    forget: (connectionId: string) => {
      forgotten.push(connectionId);
      return [];
    },
    prune: () => [],
  };
  const threads = {
    store,
    history,
    onActivity: () => () => undefined,
    setContextSource: () => undefined,
    setOwnerPostSource: () => undefined,
    setHistorySource: () => undefined,
    setOutbound: () => undefined,
  };
  const agentIds = new Set(setup.agents ?? []);
  const agents = {
    listAgents: () => [...agentIds].map((id) => ({ id, name: id })),
    respondToApproval: () => Effect.void,
    approvalExecutionThreadId: () => undefined,
    onEvent: () => () => undefined,
    createAgentProfile: () => Effect.die("unused: createAgentProfile"),
    createMemory: () => undefined,
    ensureDeletable: () => Effect.void,
    deleteAgent: (id: string) =>
      Effect.sync(() => {
        agentIds.delete(id);
      }),
    sidebarChatIds: () => new Set<string>(),
  };
  const values = new Map<string, Record<string, string>>(
    Object.entries(setup.credentials ?? {}).map(([id, value]) => [id, { ...value }]),
  );
  const credentials = {
    keys: () => [...values.keys()],
    status: (id: string) => (values.has(id) ? "saved" : "missing"),
    get: (id: string) => {
      const value = values.get(id);
      return value ? { ...value } : null;
    },
    set: (id: string, value: Record<string, string>) => Effect.sync(() => void values.set(id, { ...value })),
    clear: (id: string) => Effect.sync(() => void values.delete(id)),
    retain: () => Effect.void,
  };
  const stores = new Set(setup.stores ?? []);
  const files = new Set(setup.files ?? []);
  let policy: Json = null;
  const runtime: Json = {
    setPolicy: (value: Json) => {
      policy = value;
    },
    get policy() {
      return policy;
    },
    load: () => Effect.succeed({ newStoreKey: () => new Uint8Array(32) }),
    open: () => {
      throw new Error("The WhatsApp store cannot be opened.");
    },
    get: () => null,
    promote: () => undefined,
    close: () => undefined,
    closeAll: () => undefined,
    delete: (storeId: string) => void stores.delete(storeId),
    deleteFiles: (connectionId: string) => void files.delete(connectionId),
    deleteSavedFiles: () => undefined,
    pruneFiles: () => undefined,
  };
  const driver = {
    platform: "whatsapp",
    requiredCredential: "whatsappStoreKey",
    createAdapter: () => ({ platform: "whatsapp", identify: () => Effect.never }),
    createTransport: () => ({ start: () => undefined, reconnect: () => undefined, stop: () => Effect.void }),
  };
  const service = new MessagingService({
    threads: threads as never,
    agents: agents as never,
    credentials: credentials as never,
    drivers: [driver as never],
    downloadsRoot: "/tmp/codebot-whatsapp-recorder",
    ...(setup.whatsapp === false ? {} : { whatsapp: runtime as never }),
  });
  const capabilities = new Set(setup.remote?.capabilities ?? []);
  const answers = setup.remote?.answers ?? {};
  const requests: Json[] = [];
  const remoteServers = {
    supportsCapability: (_serverId: string, capability: string) => capabilities.has(capability),
    request: (serverId: string, path: string, decoder: (value: unknown) => unknown, init: Json) => {
      requests.push({ serverId, path, method: init?.method ?? "GET", body: init?.body ?? null });
      const answer = answers[path];
      if (answer && typeof answer === "object" && answer.$fail)
        return Effect.fail(
          new RemoteWorkflowError({
            cause: new RemoteRequestError(answer.$fail.status, answer.$fail.message, answer.$fail.code ?? null, null),
          }),
        );
      return Effect.try({
        try: () => {
          try {
            return decoder(answer === undefined ? null : answer);
          } catch (error) {
            throw new RemoteProtocolError("protocol_error", sourceText("error.remote.unsafeData"), null, {
              cause: error,
            });
          }
        },
        catch: (cause) => new RemoteWorkflowError({ cause }),
      });
    },
  };
  const groups = messagingIpcHandlers({
    messaging: service as never,
    remoteServers: remoteServers as never,
    relayedInstalls: { remember: () => undefined } as never,
    openExternal: async () => undefined,
  });
  const endpoints = IPC_ENDPOINTS.messaging as Record<string, { kind: string; channel: string }>;
  for (const [name, bound] of Object.entries(groups.messaging as Record<string, (channel: string) => void>))
    bound(endpoints[name].channel);
  const snapshot = () => ({
    connections: records.map((record) => ({ ...record })),
    senders: Object.fromEntries(
      records.map((record) => [record.connectionId, store.allowedSenders(record.connectionId)]),
    ),
    credentials: Object.fromEntries([...values.entries()].sort(([a], [b]) => (a < b ? -1 : 1))),
    stores: [...stores].sort(),
    files: [...files].sort(),
    forgotten: [...forgotten],
    agents: [...agentIds].sort(),
  });
  return { policy: () => policy, snapshot, requests };
}

const codes = new Map<string, string>();
function normalize(value: Json): Json {
  const text = JSON.stringify(value ?? null).replace(ISO, "<time>");
  let normalized = text;
  for (const [code, name] of codes) normalized = normalized.split(`"${code}"`).join(`"${name}"`);
  return JSON.parse(normalized);
}

function resolve(value: Json): Json {
  if (typeof value === "string" && /^<code\d+>$/.test(value)) {
    for (const [code, name] of codes) if (name === value) return code;
  }
  if (Array.isArray(value)) return value.map(resolve);
  if (value && typeof value === "object")
    return Object.fromEntries(Object.entries(value).map(([k, v]) => [k, resolve(v)]));
  return value;
}

async function call(channel: string, payload: Json): Promise<Json> {
  const handler = handlers.get(channel);
  if (!handler) throw new Error(`no handler for ${channel}`);
  try {
    const value = await handler(EVENT, payload);
    return { ok: value === undefined ? null : value };
  } catch (error) {
    const failure = error as Error;
    const reference = /^Error\[ref:(.+)\]$/.exec(failure.name)?.[1] ?? null;
    return { error: { message: failure.message, reference } };
  }
}

async function scenario(name: string, setup: Setup, steps: Json[]): Promise<Json> {
  codes.clear();
  const env = environment(setup);
  const recorded: Json[] = [];
  for (const step of steps) {
    if (step.pair) {
      const [workspaceId, senderId, senderName] = step.pair;
      const answer = env.policy()?.pairing(workspaceId, senderId, senderName) ?? null;
      if (answer && !codes.has(answer.code)) codes.set(answer.code, `<code${codes.size + 1}>`);
      recorded.push({ pair: step.pair, result: normalize(answer), state: normalize(env.snapshot()) });
      continue;
    }
    const before = env.requests.length;
    const result = await call(step.channel, resolve(step.payload));
    recorded.push({
      channel: step.channel,
      payload: step.payload,
      result: normalize(result),
      requests: normalize(env.requests.slice(before)),
      state: normalize(env.snapshot()),
    });
  }
  return { name, setup, steps: recorded };
}

// --- the cases ------------------------------------------------------------------------------------------------------

const NUMBER = "15550001111";
const OTHER = "15550002222";
const CONN = "messaging-wa-1";
const CONN_OTHER = "messaging-wa-2";
const CONN_TG = "messaging-tg-1";
const GROUP_ID = "120363000000000001@g.us";
const base: Setup = {
  connections: [
    { connectionId: CONN_TG, platform: "telegram", workspaceId: "-100200", workspaceName: "Team chat" },
    { connectionId: CONN, platform: "whatsapp", workspaceId: NUMBER, workspaceName: "Ann (+1 555-000-1111)" },
    { connectionId: CONN_OTHER, platform: "whatsapp", workspaceId: OTHER, workspaceName: "+1 555-000-2222" },
  ],
  credentials: {
    [CONN]: { whatsappStoreKey: "a2V5a2V5a2V5a2V5a2V5a2V5a2V5a2V5a2V5a2V5a2U=", storeId: "store-1", ownNumber: "0" },
    [CONN_TG]: { botId: "1" },
  },
  stores: ["store-1", "store-old"],
  files: [CONN, CONN_OTHER],
};
const local = (channel: string, payload?: Json) => ({ channel, payload: payload === undefined ? null : payload });
const host = (channel: string, payload: Json, serverId = "local") => ({ channel, payload: { serverId, payload } });
const W = (extra: Json = {}) => ({ workspaceId: NUMBER, ...extra });

const decodeCorpus: Json[] = [
  // getWhatsAppOverview, getWhatsAppLinkState, cancelWhatsAppLink take no payload: anything is ignored.
  local("messaging:get-whatsapp-overview", { anything: 1 }),
  local("messaging:get-whatsapp-link-state", "x"),
  ...[
    null,
    "qr",
    [],
    {},
    { method: "qr" },
    { method: "qr", ownNumber: "yes" },
    { method: "sms", ownNumber: true },
    { method: "code", ownNumber: true },
    { method: "code", phoneNumber: "12", ownNumber: true },
    { method: "code", phoneNumber: 15550001111, ownNumber: true },
    { method: "code", phoneNumber: "+1 (555) 000-1111x", ownNumber: true },
  ].map((payload) => local("messaging:start-whatsapp-link", payload)),
  ...[null, {}, { workspaceId: "" }, { workspaceId: "   " }, { workspaceId: 5 }, { workspaceId: "x".repeat(129) }].map(
    (payload) => local("messaging:disconnect-whatsapp-number", payload),
  ),
  ...[null, { workspaceId: NUMBER }, { workspaceId: NUMBER, enabled: "true" }, { enabled: true }].map((payload) =>
    local("messaging:set-whatsapp-enabled", payload),
  ),
  ...[null, { provider: "nope" }, { model: 5 }, { reasoningEffort: "extreme" }, { model: "" }].map((payload) =>
    local("messaging:add-whatsapp-orchestrator", payload),
  ),
  ...[
    null,
    W(),
    W({ sender: null }),
    W({ sender: { id: "12", kind: "contact", name: "A" } }),
    W({ sender: { id: "15550003333", kind: "person", name: "A" } }),
    W({ sender: { id: "15550003333", kind: "contact", name: 5 } }),
    W({ sender: { id: "15550003333", kind: "contact", name: "x".repeat(257) } }),
    W({ sender: { id: "1203@g.us", kind: "group", name: "G" } }),
    W({ sender: { id: GROUP_ID, kind: "group", name: "G", readOnly: "no" } }),
    { sender: { id: "15550003333", kind: "contact", name: "A" } },
    { workspaceId: "", sender: { id: "15550003333", kind: "contact", name: "A" } },
  ].map((payload) => local("messaging:add-whatsapp-sender", payload)),
  ...[null, W(), W({ senderId: "" }), W({ senderId: "x".repeat(129) }), { senderId: "1" }].map((payload) =>
    local("messaging:remove-whatsapp-sender", payload),
  ),
  ...[
    null,
    W({ approve: true }),
    W({ code: "ABC123" }),
    W({ code: "ABC12", approve: true }),
    W({ code: "ABC1234", approve: true }),
    W({ code: "abc-12", approve: true }),
    W({ code: 123456, approve: true }),
    { code: "ABC123", approve: true },
  ].map((payload) => local("messaging:answer-whatsapp-request", payload)),
  ...[null, W(), W({ ownNumber: 1 }), { ownNumber: true }].map((payload) =>
    local("messaging:set-whatsapp-own-number", payload),
  ),
  ...[null, W(), W({ workingMessage: "1" }), { workingMessage: true }].map((payload) =>
    local("messaging:set-whatsapp-working-message", payload),
  ),
  ...[null, W(), W({ statusReactions: 0 }), { statusReactions: true }].map((payload) =>
    local("messaging:set-whatsapp-status-reactions", payload),
  ),
  ...[
    null,
    W({ readOnly: true }),
    W({ senderId: "1" }),
    W({ senderId: "", readOnly: true }),
    { senderId: "1", readOnly: true },
  ].map((payload) => local("messaging:set-whatsapp-sender-read-only", payload)),
  ...[null, {}, W({ extra: 1 }), { workspaceId: null }].map((payload) =>
    local("messaging:list-whatsapp-groups", payload),
  ),
  ...[null, {}, { workspaceId: 7 }].map((payload) => local("messaging:reconnect-whatsapp-number", payload)),
  // The scope of the host channels is read before the payload.
  { channel: "messaging:host-get-whatsapp-overview", payload: "x" },
  { channel: "messaging:host-get-whatsapp-overview", payload: {} },
  { channel: "messaging:host-get-whatsapp-overview", payload: { serverId: "   " } },
  { channel: "messaging:host-get-whatsapp-overview", payload: { serverId: "s".repeat(129) } },
  { channel: "messaging:host-start-whatsapp-link", payload: { payload: { method: "qr", ownNumber: true } } },
  { channel: "messaging:host-start-whatsapp-link", payload: { serverId: "local", payload: { method: "x" } } },
  { channel: "messaging:host-start-whatsapp-link", payload: { serverId: "remote-1", payload: { method: "x" } } },
  { channel: "messaging:host-add-whatsapp-sender", payload: { serverId: "remote-1", payload: W({ sender: {} }) } },
  { channel: "messaging:host-list-whatsapp-groups", payload: { serverId: "local" } },
  { channel: "messaging:host-add-whatsapp-orchestrator", payload: { serverId: "remote-1", payload: "ignored" } },
];

const unsupportedSteps: Json[] = [
  local("messaging:get-whatsapp-overview"),
  local("messaging:get-whatsapp-link-state"),
  local("messaging:start-whatsapp-link", { method: "qr", ownNumber: true }),
  local("messaging:cancel-whatsapp-link"),
  local("messaging:disconnect-whatsapp-number", W()),
  local("messaging:list-whatsapp-groups", W()),
  local("messaging:add-whatsapp-sender", W({ sender: { id: "15550003333", kind: "contact", name: "A" } })),
  local("messaging:remove-whatsapp-sender", W({ senderId: "15550003333" })),
  local("messaging:answer-whatsapp-request", W({ code: "ABC123", approve: true })),
  local("messaging:set-whatsapp-own-number", W({ ownNumber: true })),
  local("messaging:set-whatsapp-working-message", W({ workingMessage: true })),
  local("messaging:set-whatsapp-status-reactions", W({ statusReactions: true })),
  local("messaging:set-whatsapp-sender-read-only", W({ senderId: "15550003333", readOnly: true })),
  host("messaging:host-get-whatsapp-overview", null),
  host("messaging:host-get-whatsapp-link-state", null),
  host("messaging:host-start-whatsapp-link", { method: "qr", ownNumber: false }),
  host("messaging:host-cancel-whatsapp-link", null),
];

const settingsSteps: Json[] = [
  local("messaging:get-whatsapp-overview"),
  host("messaging:host-get-whatsapp-overview", null),
  local("messaging:add-whatsapp-sender", W({ sender: { id: "+1 (555) 000-3333", kind: "contact", name: "  Bea  " } })),
  local("messaging:add-whatsapp-sender", W({ sender: { id: GROUP_ID, kind: "group", name: "   " } })),
  local("messaging:add-whatsapp-sender", W({ sender: { id: "15550004444", kind: "contact", name: "" } })),
  local("messaging:add-whatsapp-sender", W({ sender: { id: "15550003333", kind: "contact", name: "Bea B" } })),
  local("messaging:add-whatsapp-sender", {
    workspaceId: "15550009999",
    sender: { id: "15550003333", kind: "contact", name: "x" },
  }),
  local("messaging:add-whatsapp-sender", {
    workspaceId: OTHER,
    sender: { id: "15550003333", kind: "contact", name: "x" },
  }),
  host("messaging:host-add-whatsapp-sender", W({ sender: { id: "5511987654321", kind: "contact", name: "Rio" } })),
  local("messaging:set-whatsapp-sender-read-only", W({ senderId: "15550003333", readOnly: true })),
  local("messaging:set-whatsapp-sender-read-only", W({ senderId: "15550000000", readOnly: true })),
  host("messaging:host-set-whatsapp-sender-read-only", W({ senderId: GROUP_ID, readOnly: true })),
  local("messaging:get-whatsapp-overview"),
  local("messaging:set-whatsapp-sender-read-only", W({ senderId: GROUP_ID, readOnly: false })),
  local("messaging:remove-whatsapp-sender", W({ senderId: "15550004444" })),
  local("messaging:remove-whatsapp-sender", W({ senderId: "15550004444" })),
  host("messaging:host-remove-whatsapp-sender", W({ senderId: "not-there" })),
  local("messaging:remove-whatsapp-sender", { workspaceId: OTHER, senderId: "1" }),
  local("messaging:set-whatsapp-working-message", W({ workingMessage: false })),
  local("messaging:set-whatsapp-status-reactions", W({ statusReactions: false })),
  host("messaging:host-set-whatsapp-working-message", W({ workingMessage: true })),
  host("messaging:host-set-whatsapp-status-reactions", W({ statusReactions: true })),
  local("messaging:set-whatsapp-status-reactions", W({ statusReactions: false })),
  local("messaging:set-whatsapp-working-message", { workspaceId: OTHER, workingMessage: false }),
  local("messaging:set-whatsapp-status-reactions", { workspaceId: "15550009999", statusReactions: false }),
  local("messaging:set-whatsapp-own-number", { workspaceId: OTHER, ownNumber: false }),
  local("messaging:get-whatsapp-overview"),
  // Pairing requests: a number that is not the owner's, enabled.
  { pair: [NUMBER, "15550005555", "Cy"] },
  { pair: [NUMBER, "15550005555", "Cy again"] },
  { pair: [NUMBER, "15550006666", ""] },
  { pair: [NUMBER, "15550007777", "Dee"] },
  { pair: [NUMBER, "15550008888", "Full"] },
  local("messaging:get-whatsapp-overview"),
  local("messaging:answer-whatsapp-request", W({ code: "ZZZ999", approve: true })),
  local("messaging:answer-whatsapp-request", W({ code: "<code1>", approve: false })),
  local("messaging:answer-whatsapp-request", W({ code: "<code1>", approve: false })),
  host("messaging:host-answer-whatsapp-request", W({ code: "<code2>", approve: true })),
  local("messaging:get-whatsapp-overview"),
  local("messaging:answer-whatsapp-request", { workspaceId: OTHER, code: "<code3>", approve: true }),
  // The own number: requests end, no new ones.
  local("messaging:set-whatsapp-own-number", W({ ownNumber: true })),
  { pair: [NUMBER, "15550005555", "Cy"] },
  local("messaging:get-whatsapp-overview"),
  host("messaging:host-set-whatsapp-own-number", W({ ownNumber: false })),
  { pair: [NUMBER, "15550005555", "Cy"] },
  // No socket: the groups are not readable.
  local("messaging:list-whatsapp-groups", W()),
  host("messaging:host-list-whatsapp-groups", { workspaceId: "15550009999" }),
  local("messaging:get-whatsapp-link-state"),
  host("messaging:host-cancel-whatsapp-link", null),
  local("messaging:cancel-whatsapp-link"),
];

const enabledSteps: Json[] = [
  local("messaging:set-whatsapp-enabled", W({ enabled: false })),
  local("messaging:get-whatsapp-overview"),
  host("messaging:host-set-whatsapp-enabled", W({ enabled: false })),
  local("messaging:set-whatsapp-enabled", { workspaceId: "15550009999", enabled: true }),
  local("messaging:reconnect-whatsapp-number", { workspaceId: "15550009999" }),
  host("messaging:host-reconnect-whatsapp-number", { workspaceId: "15550009999" }),
  local("messaging:set-whatsapp-enabled", { workspaceId: "15550007000", enabled: true }),
  local("messaging:reconnect-whatsapp-number", { workspaceId: "15550007000" }),
];

const disconnectSteps: Json[] = [
  local("messaging:disconnect-whatsapp-number", { workspaceId: "15550009999" }),
  local("messaging:disconnect-whatsapp-number", W()),
  local("messaging:get-whatsapp-overview"),
  local("messaging:disconnect-whatsapp-number", W()),
  host("messaging:host-disconnect-whatsapp-number", { workspaceId: OTHER }),
  local("messaging:get-whatsapp-overview"),
  local("messaging:add-whatsapp-sender", W({ sender: { id: "15550003333", kind: "contact", name: "A" } })),
];

const linkSteps: Json[] = [
  local("messaging:get-whatsapp-link-state"),
  local("messaging:start-whatsapp-link", { method: "qr", phoneNumber: "+1 555 000 1111", ownNumber: true }),
  local("messaging:get-whatsapp-link-state"),
  local("messaging:cancel-whatsapp-link"),
  local("messaging:get-whatsapp-link-state"),
  host("messaging:host-start-whatsapp-link", { method: "code", phoneNumber: "+1 (555) 000-1111", ownNumber: false }),
  host("messaging:host-get-whatsapp-link-state", null),
];

const manySenders: Json[] = Array.from({ length: 200 }, (_, index) => ({
  id: String(15551000000 + index),
  kind: "contact",
  name: `Sender ${String(index).padStart(3, "0")}`,
}));

// Remote servers: every route of the WhatsApp channels, with and without the capabilities.
const R = {
  overview: "/v1/admin/connectors/whatsapp/overview",
  linkStart: "/v1/admin/connectors/whatsapp/link/start",
  linkState: "/v1/admin/connectors/whatsapp/link/state",
  linkCancel: "/v1/admin/connectors/whatsapp/link/cancel",
  disconnect: "/v1/admin/connectors/whatsapp/disconnect",
  reconnect: "/v1/admin/connectors/whatsapp/reconnect",
  enabled: "/v1/admin/connectors/whatsapp/enabled",
  orchestrator: "/v1/admin/connectors/whatsapp/orchestrator",
  groups: "/v1/admin/connectors/whatsapp/groups",
  senderAdd: "/v1/admin/connectors/whatsapp/senders/add",
  senderRemove: "/v1/admin/connectors/whatsapp/senders/remove",
  requestAnswer: "/v1/admin/connectors/whatsapp/requests/answer",
  ownNumber: "/v1/admin/connectors/whatsapp/own-number",
  workingList: "/v1/admin/connectors/whatsapp/working-message",
  workingUpdate: "/v1/admin/connectors/whatsapp/working-message/update",
  reactionsList: "/v1/admin/connectors/whatsapp/status-reactions",
  reactionsUpdate: "/v1/admin/connectors/whatsapp/status-reactions/update",
  readOnlyList: "/v1/admin/connectors/whatsapp/read-only",
  readOnlyUpdate: "/v1/admin/connectors/whatsapp/read-only/update",
};
const CAP = {
  connector: "whatsapp-connector-v1",
  working: "whatsapp-working-message-v1",
  reactions: "whatsapp-status-reactions-v1",
  readOnly: "whatsapp-read-only-v1",
};
const ALL_CAPS = Object.values(CAP);

const remoteConnection = (extra: Json = {}) => ({
  workspaceId: NUMBER,
  platform: "whatsapp",
  enabled: true,
  state: "connected",
  workspaceName: "Ann",
  botUserId: null,
  missingScopes: [],
  retryAt: null,
  credentials: "saved",
  orchestratorAgentId: null,
  ...extra,
});
const remoteAccount = (extra: Json = {}) => ({
  workspaceId: NUMBER,
  ownNumber: false,
  allowedSenders: [
    { id: "15550003333", kind: "contact", name: "Bea" },
    { id: GROUP_ID, kind: "group", name: "Team" },
  ],
  pendingRequests: [{ code: "ABC123", senderId: "15550005555", name: "Cy", expiresAt: "2026-12-10T10:00:00.000Z" }],
  ...extra,
});
const goodOverview = {
  connections: [
    remoteConnection(),
    remoteConnection({ workspaceId: OTHER, state: "future_state", credentials: "vault", mode: "relay" }),
  ],
  accounts: [remoteAccount(), remoteAccount({ workspaceId: OTHER, workingMessage: true, allowedSenders: [] })],
};
const goodLink = { status: "waiting", qr: "2@abc", code: null, workspaceId: null, error: null };

const RS = "remote-1";
const remoteCases: Json[] = [
  // Overview: the connector capability is needed; the others add their lists.
  { setup: { capabilities: [] }, step: host("messaging:host-get-whatsapp-overview", null, RS) },
  {
    setup: { capabilities: [CAP.connector], answers: { [R.overview]: goodOverview } },
    step: host("messaging:host-get-whatsapp-overview", null, RS),
  },
  {
    setup: {
      capabilities: ALL_CAPS,
      answers: {
        [R.overview]: goodOverview,
        [R.workingList]: {
          numbers: [
            { workspaceId: NUMBER, workingMessage: false },
            { workspaceId: "999", workingMessage: true },
          ],
        },
        [R.reactionsList]: { numbers: [{ workspaceId: OTHER, statusReactions: false }] },
        [R.readOnlyList]: { numbers: [{ workspaceId: NUMBER, readOnly: [GROUP_ID, "nobody"] }] },
      },
    },
    step: host("messaging:host-get-whatsapp-overview", null, RS),
  },
  {
    setup: {
      capabilities: [CAP.connector, CAP.readOnly],
      answers: { [R.overview]: goodOverview, [R.readOnlyList]: { numbers: [{ workspaceId: NUMBER, readOnly: [] }] } },
    },
    step: host("messaging:host-get-whatsapp-overview", null, RS),
  },
  {
    setup: { capabilities: ALL_CAPS, answers: { [R.overview]: goodOverview, [R.workingList]: { numbers: "no" } } },
    step: host("messaging:host-get-whatsapp-overview", null, RS),
  },
  {
    setup: {
      capabilities: ALL_CAPS,
      answers: {
        [R.overview]: goodOverview,
        [R.reactionsList]: { $fail: { status: 403, message: "Forbidden here.", code: "forbidden" } },
      },
    },
    step: host("messaging:host-get-whatsapp-overview", null, RS),
  },
  ...[
    null,
    [],
    { connections: [] },
    { connections: [], accounts: [] },
    { connections: [remoteConnection({ platform: "slack" })], accounts: [] },
    { connections: [remoteConnection({ workspaceId: "" })], accounts: [] },
    { connections: [remoteConnection({ missingScopes: ["a", 5] })], accounts: [] },
    { connections: [remoteConnection({ mode: "weird" })], accounts: [] },
    { connections: [remoteConnection({ retryAt: "x".repeat(65) })], accounts: [] },
    { connections: ["no"], accounts: [] },
    { connections: Array.from({ length: 33 }, () => remoteConnection()), accounts: [] },
    { connections: [], accounts: [remoteAccount({ ownNumber: "no" })] },
    { connections: [], accounts: [remoteAccount({ workingMessage: "yes" })] },
    { connections: [], accounts: [remoteAccount({ allowedSenders: [{ id: "12", kind: "contact", name: "x" }] })] },
    {
      connections: [],
      accounts: [remoteAccount({ allowedSenders: [{ id: GROUP_ID, kind: "group", name: "x", readOnly: true }] })],
    },
    {
      connections: [],
      accounts: [
        remoteAccount({ pendingRequests: [{ code: "abc123", senderId: "15550005555", name: "Cy", expiresAt: "t" }] }),
      ],
    },
    {
      connections: [],
      accounts: [
        remoteAccount({ pendingRequests: Array.from({ length: 4 }, () => remoteAccount().pendingRequests[0]) }),
      ],
    },
  ].map((answer) => ({
    setup: { capabilities: [CAP.connector], answers: { [R.overview]: answer } },
    step: host("messaging:host-get-whatsapp-overview", null, RS),
  })),
  // Link.
  {
    setup: { capabilities: [] },
    step: host("messaging:host-start-whatsapp-link", { method: "qr", ownNumber: true }, RS),
  },
  ...[
    goodLink,
    { ...goodLink, status: "failed", error: "weird" },
    { ...goodLink, status: "failed", error: 5 },
    { ...goodLink, code: "ABCD-1234" },
    { ...goodLink, code: "ABCD1234" },
    { ...goodLink, workspaceId: "" },
    { ...goodLink, qr: "q".repeat(1025) },
    { ...goodLink, status: "done" },
    null,
  ].map((answer) => ({
    setup: { capabilities: [CAP.connector], answers: { [R.linkStart]: answer } },
    step: host(
      "messaging:host-start-whatsapp-link",
      { method: "code", phoneNumber: "+1 555 000 1111", ownNumber: true },
      RS,
    ),
  })),
  {
    setup: {
      capabilities: [CAP.connector],
      answers: { [R.linkState]: { ...goodLink, status: "linked", workspaceId: NUMBER } },
    },
    step: host("messaging:host-get-whatsapp-link-state", null, RS),
  },
  { setup: { capabilities: [] }, step: host("messaging:host-get-whatsapp-link-state", null, RS) },
  {
    setup: { capabilities: [CAP.connector], answers: { [R.linkCancel]: { anything: true } } },
    step: host("messaging:host-cancel-whatsapp-link", null, RS),
  },
  { setup: { capabilities: [] }, step: host("messaging:host-cancel-whatsapp-link", null, RS) },
  // The number's routes.
  {
    setup: { capabilities: [CAP.connector], answers: { [R.disconnect]: {} } },
    step: host("messaging:host-disconnect-whatsapp-number", W(), RS),
  },
  {
    setup: {
      capabilities: [CAP.connector],
      answers: { [R.disconnect]: { $fail: { status: 500, message: "Host failed." } } },
    },
    step: host("messaging:host-disconnect-whatsapp-number", W(), RS),
  },
  { setup: { capabilities: [CAP.connector] }, step: host("messaging:host-reconnect-whatsapp-number", W(), RS) },
  { setup: { capabilities: [] }, step: host("messaging:host-reconnect-whatsapp-number", W(), RS) },
  {
    setup: { capabilities: [CAP.connector] },
    step: host("messaging:host-set-whatsapp-enabled", W({ enabled: false }), RS),
  },
  {
    setup: { capabilities: [CAP.connector], answers: { [R.orchestrator]: { agentId: "agent-1", sectionId: null } } },
    step: host("messaging:host-add-whatsapp-orchestrator", null, RS),
  },
  {
    setup: {
      capabilities: [CAP.connector],
      answers: { [R.orchestrator]: { agentId: "agent-1", sectionId: "s".repeat(129) } },
    },
    step: host("messaging:host-add-whatsapp-orchestrator", null, RS),
  },
  {
    setup: { capabilities: [CAP.connector], answers: { [R.orchestrator]: { agentId: "agent-1" } } },
    step: host("messaging:host-add-whatsapp-orchestrator", null, RS),
  },
  ...[
    { groups: [{ id: GROUP_ID, name: "Team" }] },
    { groups: [] },
    { groups: [{ id: "1203", name: "Team" }] },
    { groups: [{ id: GROUP_ID, name: "x".repeat(257) }] },
    { groups: "none" },
    {},
  ].map((answer) => ({
    setup: { capabilities: [CAP.connector], answers: { [R.groups]: answer } },
    step: host("messaging:host-list-whatsapp-groups", W(), RS),
  })),
  {
    setup: { capabilities: [CAP.connector] },
    step: host(
      "messaging:host-add-whatsapp-sender",
      W({ sender: { id: "+1 (555) 000-3333", kind: "contact", name: "  " } }),
      RS,
    ),
  },
  {
    setup: { capabilities: [CAP.connector] },
    step: host(
      "messaging:host-add-whatsapp-sender",
      W({ sender: { id: GROUP_ID, kind: "group", name: "Team", readOnly: true } }),
      RS,
    ),
  },
  {
    setup: { capabilities: [CAP.connector] },
    step: host("messaging:host-remove-whatsapp-sender", W({ senderId: "15550003333" }), RS),
  },
  {
    setup: { capabilities: [CAP.connector] },
    step: host("messaging:host-answer-whatsapp-request", W({ code: " abc123 ", approve: false }), RS),
  },
  {
    setup: { capabilities: [CAP.connector] },
    step: host("messaging:host-set-whatsapp-own-number", W({ ownNumber: true }), RS),
  },
  {
    setup: { capabilities: [CAP.connector] },
    step: host("messaging:host-set-whatsapp-working-message", W({ workingMessage: false }), RS),
  },
  {
    setup: { capabilities: [CAP.connector, CAP.working] },
    step: host("messaging:host-set-whatsapp-working-message", W({ workingMessage: false }), RS),
  },
  {
    setup: { capabilities: [CAP.working] },
    step: host("messaging:host-set-whatsapp-working-message", W({ workingMessage: true }), RS),
  },
  {
    setup: { capabilities: [CAP.connector] },
    step: host("messaging:host-set-whatsapp-status-reactions", W({ statusReactions: false }), RS),
  },
  {
    setup: { capabilities: [CAP.connector, CAP.reactions] },
    step: host("messaging:host-set-whatsapp-status-reactions", W({ statusReactions: false }), RS),
  },
  {
    setup: { capabilities: [CAP.connector] },
    step: host("messaging:host-set-whatsapp-sender-read-only", W({ senderId: GROUP_ID, readOnly: true }), RS),
  },
  {
    setup: { capabilities: [CAP.connector, CAP.readOnly] },
    step: host("messaging:host-set-whatsapp-sender-read-only", W({ senderId: GROUP_ID, readOnly: true }), RS),
  },
  {
    setup: { capabilities: [CAP.readOnly] },
    step: host("messaging:host-set-whatsapp-sender-read-only", W({ senderId: GROUP_ID, readOnly: false }), RS),
  },
  {
    setup: {
      capabilities: [CAP.connector],
      answers: { [R.ownNumber]: { $fail: { status: 404, message: "Not found.", code: "not_found" } } },
    },
    step: host("messaging:host-set-whatsapp-own-number", W({ ownNumber: false }), RS),
  },
];

const scenarios: Json[] = [];
scenarios.push(await scenario("decode", base, decodeCorpus));
scenarios.push(await scenario("unsupported", { ...base, whatsapp: false }, unsupportedSteps));
scenarios.push(await scenario("settings", base, settingsSteps));
scenarios.push(
  await scenario("too many senders", { ...base, senders: { [CONN]: manySenders } }, [
    local("messaging:add-whatsapp-sender", W({ sender: { id: "15550003333", kind: "contact", name: "One more" } })),
    local("messaging:add-whatsapp-sender", W({ sender: { id: "15551000007", kind: "contact", name: "Renamed" } })),
    { pair: [NUMBER, "15550005555", "Cy"] },
    local("messaging:answer-whatsapp-request", W({ code: "<code1>", approve: true })),
    local("messaging:get-whatsapp-overview"),
  ]),
);
scenarios.push(
  await scenario(
    "enabled",
    {
      ...base,
      connections: [
        ...(base.connections ?? []),
        {
          connectionId: "messaging-wa-3",
          platform: "whatsapp",
          workspaceId: "15550007000",
          workspaceName: "Gone",
          lastErrorCode: "removed",
        },
      ],
    },
    enabledSteps,
  ),
);
scenarios.push(await scenario("disconnect", base, disconnectSteps));
scenarios.push(
  await scenario("no numbers", { connections: [base.connections?.[0]], credentials: { [CONN_TG]: { botId: "1" } } }, [
    local("messaging:add-whatsapp-orchestrator", {}),
    host("messaging:host-add-whatsapp-orchestrator", null),
    local("messaging:get-whatsapp-overview"),
    local("messaging:set-whatsapp-own-number", W({ ownNumber: true })),
  ]),
);
scenarios.push(
  await scenario(
    "disconnect orchestrator",
    {
      ...base,
      agents: ["agent-wa", "agent-shared"],
      connections: [
        {
          connectionId: CONN,
          platform: "whatsapp",
          workspaceId: NUMBER,
          workspaceName: "Ann",
          orchestratorAgentId: "agent-wa",
        },
        {
          connectionId: CONN_OTHER,
          platform: "whatsapp",
          workspaceId: OTHER,
          workspaceName: "Bob",
          orchestratorAgentId: "agent-shared",
        },
        {
          connectionId: "messaging-wa-4",
          platform: "whatsapp",
          workspaceId: "15550004000",
          workspaceName: "Cy",
          orchestratorAgentId: "agent-shared",
        },
      ],
      credentials: {
        [CONN]: base.credentials?.[CONN] ?? {},
        [CONN_OTHER]: { whatsappStoreKey: "a2V5", storeId: "store-2" },
        "messaging-wa-4": { whatsappStoreKey: "a2V5", storeId: "store-4" },
      },
      stores: ["store-1", "store-2", "store-4"],
    },
    [
      local("messaging:disconnect-whatsapp-number", { workspaceId: OTHER }),
      local("messaging:disconnect-whatsapp-number", W()),
      local("messaging:get-whatsapp-overview"),
    ],
  ),
);
scenarios.push(await scenario("link", base, linkSteps));
const remote: Json[] = [];
for (const item of remoteCases) {
  const recorded = await scenario("remote", { ...base, remote: item.setup }, [item.step]);
  remote.push({ setup: item.setup, ...recorded.steps[0] });
}

const fixture = { channels: WHATSAPP, scenarios, remote };
writeFileSync(join(out, "whatsapp-ipc.json"), `${JSON.stringify(fixture, null, 1)}\n`);
console.log(
  `whatsapp-ipc.json: ${scenarios.reduce((n, s) => n + s.steps.length, 0)} steps in ${scenarios.length} scenarios, ${remote.length} remote cases`,
);
