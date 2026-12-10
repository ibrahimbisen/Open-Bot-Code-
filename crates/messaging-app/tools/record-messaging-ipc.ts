// biome-ignore-all lint: fixture recorder script, run by hand with bun; it feeds loose values to the code under test.
// Records tests/fixtures/messaging-ipc.json from the REAL Electron handlers of the 33 Slack, Discord, Telegram,
// direct-mode and host channels of src/main/ipc/messaging-handlers.ts (through src/main/trusted-ipc.ts) over the REAL
// TypeScript MessagingService. src/ipc_tests.rs plays each fake the same way and replays the steps against the Rust
// channels. The fakes:
// - the messaging store (the seeded connections and allowed roles), the history (it notes `forget`), the credentials
//   (`unreadable` for the seeded ids), the agents (ids; profiles and memories are noted), the sidebar layout store;
// - the drivers of Slack, Discord and Telegram (also the direct ones): an adapter whose `identify` gives the seeded
//   identity or fails (a connection state, or any error), Discord roles, and a transport that reports a state;
// - the relay ingress: its state, whether its Telegram route is there, the Telegram calls, holds and reconnects;
// - the direct-mode port: canned probes and failures;
// - the app ports of src/main/application-services.ts (`slackApp`, `discordApp`, `telegramApp`) as written there,
//   over a fake account: `requestAuthorized` (canned answers by path, decoded as there), the unlink and link calls;
// - the Slack Web API of `auth.revoke`: a local server;
// - the remote servers: canned answers per route, the decoder applied as RemoteServerClient does.
// Each step keeps the answer (or the error's text and reference, as the renderer gets them), the calls it made in
// their order, and the state after it.
//   ~/Developer/heavy-lock.sh ~/.bun/bin/bun --preload ./crates/messaging-app/tools/record-whatsapp-stub.ts \
//     crates/messaging-app/tools/record-messaging-ipc.ts
//   ~/Developer/heavy-lock.sh ./node_modules/.bin/biome format --write crates/messaging-app/tests/fixtures/messaging-ipc.json
import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { IPC_ENDPOINTS } from "@codebot/contracts/ipc";
import { decodeRecord, requiredString } from "@codebot/contracts/ipc-decoding";
import { sourceText } from "@codebot/i18n/source";
import { Effect } from "effect";
import { AgentLifecycleFailed } from "../../../src/backend/agent-service";
import { DiscordConnectFailed, toDiscordConnectFailed } from "../../../src/backend/messaging/discord/discord-connect";
import { MessagingOperationFailed, MessagingService } from "../../../src/backend/messaging/messaging-service";
import {
  DiscordApiError,
  MessagingAdapterError,
  MessagingConnectionError,
} from "../../../src/backend/messaging/messaging-types";
import { SlackConnectFailed, toSlackConnectFailed } from "../../../src/backend/messaging/slack/slack-connect";
import { messagingIpcHandlers } from "../../../src/main/ipc/messaging-handlers";
import { RemoteProtocolError, RemoteRequestError } from "../../../src/main/remote-server-errors";
import { RemoteWorkflowError } from "../../../src/main/remote-service-effects";
import { DirectModeError } from "../../../src/main/rust-bridge/messaging-direct";

type Json = any;

const out = join(dirname(fileURLToPath(import.meta.url)), "..", "tests", "fixtures");
mkdirSync(out, { recursive: true });
delete process.env.ELECTRON_RENDERER_URL;

const handlers = (globalThis as Json).__whatsappIpc as Map<string, (event: unknown, payload: unknown) => unknown>;
const EVENT = { senderFrame: { url: "codebot-app://app/index.html" } };

const CHANNELS = Object.values(IPC_ENDPOINTS.messaging as Record<string, { kind: string; channel: string }>)
  .filter((endpoint) => endpoint.kind === "request" && !endpoint.channel.includes("whatsapp"))
  .map((endpoint) => endpoint.channel);
if (CHANNELS.length !== 33) throw new Error(`expected 33 channels, got ${CHANNELS.length}`);

/** A failure of a fake: its text, and the reference the renderer reads (`reference` of the error). */
interface Failure {
  message: string;
  reference?: string | null;
  code?: string;
  status?: number;
}

interface AdapterSpec {
  /** `ok`: the identity; `state`: MessagingConnectionError(state); `error`: any other error. */
  identify?: { ok?: Json; state?: string; error?: string };
  /** The transport's first state report. */
  transport?: string;
  /** Discord roles, or `{ fail: code }` (a DiscordApiError). */
  roles?: Json[] | { fail: string };
}

interface Setup {
  connections?: Json[];
  credentials?: Record<string, Record<string, string>>;
  /** The token file could not be decrypted: these are its connections (src/credentials.rs keeps them until a write). */
  unreadable?: string[];
  roles?: Record<string, Json[]>;
  agents?: string[];
  /** Agents that `ensureDeletable` refuses. */
  busy?: string[];
  /** The sidebar layout (`false`: the service has no sidebar store); `sidebarFails`: `mutate` fails. */
  sidebar?: Json | false;
  sidebarFails?: boolean;
  chatIds?: string[];
  hostId?: string | null;
  /** The account's answers by path (`requestAuthorized`), `{ $fail }` for a failure. */
  account?: Record<string, Json>;
  /** The unlink calls that fail, by platform. */
  unlinkFails?: Record<string, Failure>;
  /** `createTelegramLink`: an answer or `{ $fail }`. */
  telegramLink?: Json;
  ingress?: { state?: string; telegram?: boolean; callFails?: boolean };
  adapters?: Record<string, AdapterSpec>;
  /** The direct port: `probe` answers by platform (`{ $fail: { code, message } }` fails), `saveFails`, `forgetFails`. */
  direct?: { probe?: Record<string, Json>; saveFails?: Json; forgetFails?: Json };
  /** The Slack Web API's answer to `auth.revoke`: a JSON body, or `{ $status }`. */
  slack?: Json;
  remote?: { capabilities?: string[]; answers?: Record<string, Json> };
}

function failure(spec: Failure): Error {
  const error = new Error(spec.message);
  if (spec.reference) Object.assign(error, { reference: spec.reference });
  if (spec.code) Object.assign(error, { code: spec.code });
  if (spec.status) Object.assign(error, { status: spec.status });
  return error;
}

// The Slack Web API: one local server; each environment sets its answer and log.
let slackAnswer: Json = { ok: true, revoked: true };
let slackLog: Json[] = [];
const slackServer = Bun.serve({
  port: 0,
  hostname: "127.0.0.1",
  fetch: async (request) => {
    const url = new URL(request.url);
    slackLog.push({
      call: "slack",
      method: request.method,
      path: url.pathname,
      authorization: request.headers.get("authorization"),
    });
    if (slackAnswer && typeof slackAnswer === "object" && "$status" in slackAnswer)
      return new Response("unavailable", { status: slackAnswer.$status });
    return Response.json(slackAnswer);
  },
});
const SLACK_ORIGIN = `http://127.0.0.1:${slackServer.port}`;

/** One environment: the fakes, the service and the registered handlers. */
function environment(setup: Setup) {
  handlers.clear();
  const log: Json[] = [];
  slackLog = log;
  slackAnswer = setup.slack ?? { ok: true, revoked: true };
  const records: Json[] = (setup.connections ?? []).map((record) => ({
    botUserId: null,
    appId: null,
    orchestratorAgentId: null,
    lastErrorCode: null,
    enabled: true,
    ...record,
  }));
  // The allowed roles as the SQL store keeps them: `ORDER BY created_at, role_name, role_id`, one time per call.
  let clock = 0;
  const roles = new Map<string, Json[]>();
  const replaceRoles = (connectionId: string, list: Json[]) => {
    const at = ++clock;
    const current = roles.get(connectionId) ?? [];
    roles.set(
      connectionId,
      list.map((role) => {
        const existing = current.find((candidate) => candidate.id === role.id);
        return { id: role.id, name: role.name, at: existing ? existing.at : at };
      }),
    );
  };
  const listRoles = (connectionId: string) =>
    [...(roles.get(connectionId) ?? [])]
      .sort((a, b) =>
        a.at !== b.at
          ? a.at - b.at
          : a.name !== b.name
            ? a.name < b.name
              ? -1
              : 1
            : a.id < b.id
              ? -1
              : a.id > b.id
                ? 1
                : 0,
      )
      .map(({ id, name }) => ({ id, name }));
  for (const [connectionId, list] of Object.entries(setup.roles ?? {})) replaceRoles(connectionId, list);
  let created = 0;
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
    ensureConnection: (platform: string, workspaceId: string, workspaceName: string) => {
      const existing = records.find(
        (candidate) => candidate.platform === platform && candidate.workspaceId === workspaceId,
      );
      if (existing) return { ...existing };
      const record = {
        connectionId: `messaging-new-${++created}`,
        platform,
        workspaceId,
        workspaceName,
        enabled: false,
        botUserId: null,
        appId: null,
        orchestratorAgentId: null,
        lastErrorCode: null,
      };
      records.push(record);
      return { ...record };
    },
    updateConnection: (id: string, changes: Json) => {
      const record = records.find((candidate) => candidate.connectionId === id);
      if (record) Object.assign(record, changes);
    },
    allowedRoles: (connectionId: string) => listRoles(connectionId),
    replaceAllowedRoles: (connectionId: string, list: Json[]) => replaceRoles(connectionId, list),
    allowedSenders: () => [],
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
  const busy = new Set(setup.busy ?? []);
  let agentCount = 0;
  const agents = {
    listAgents: () => [...agentIds].map((id) => ({ id, name: id })),
    respondToApproval: () => Effect.void,
    approvalExecutionThreadId: () => undefined,
    onEvent: () => () => undefined,
    createAgentProfile: (input: Json) =>
      Effect.sync(() => {
        log.push({ call: "profile", input });
        const id = `agent-new-${++agentCount}`;
        agentIds.add(id);
        return { id, name: input.name };
      }),
    createMemory: (input: Json) => void log.push({ call: "memory", agentId: input.agentId, text: input.text }),
    ensureDeletable: (agentId: string) =>
      busy.has(agentId)
        ? Effect.fail(
            new AgentLifecycleFailed({ operation: "ensureDeletable", cause: new Error("The agent is working.") }),
          )
        : Effect.void,
    deleteAgent: (agentId: string) =>
      Effect.sync(() => {
        agentIds.delete(agentId);
      }),
    sidebarChatIds: () => new Set<string>(setup.chatIds ?? []),
  };

  const values = new Map<string, Record<string, string>>(
    Object.entries(setup.credentials ?? {}).map(([id, value]) => [id, { ...value }]),
  );
  // The token file as the app's store keeps it: a file it could not decrypt stays as it is (its connections are
  // `unreadable`) until a write; a clear takes one connection out of it; a set starts a new file.
  const unreadable = new Set(setup.unreadable ?? []);
  const credentials = {
    keys: () => [...values.keys()],
    status: (id: string) => (values.has(id) ? "saved" : unreadable.has(id) ? "unreadable" : "missing"),
    get: (id: string) => {
      const value = values.get(id);
      return value ? { ...value } : null;
    },
    set: (id: string, value: Record<string, string>) =>
      Effect.sync(() => {
        if (unreadable.size > 0) {
          unreadable.clear();
          values.clear();
        }
        values.set(id, { ...value });
      }),
    clear: (id: string) =>
      Effect.sync(() => {
        if (unreadable.size > 0) unreadable.delete(id);
        else values.delete(id);
      }),
    retain: (ids: ReadonlySet<string>) =>
      Effect.sync(() => {
        if (unreadable.size > 0) return;
        for (const id of [...values.keys()]) if (!ids.has(id)) values.delete(id);
      }),
  };

  // The sidebar layout store (as FakeSidebar of src/bindings.rs).
  // A copy: the setup is written to the fixture as given, not as the steps left it.
  let layout: Json =
    setup.sidebar === false ? null : structuredClone(setup.sidebar ?? { sections: [], agentAssignments: {} });
  const sidebarActions: Json[] = [];
  const sidebar =
    setup.sidebar === false
      ? undefined
      : {
          getSnapshot: () => structuredClone(layout),
          mutate: (action: Json) =>
            Effect.suspend(() => {
              sidebarActions.push(action);
              if (setup.sidebarFails) return Effect.fail({ cause: new Error("The sidebar could not be saved.") });
              if (action.type === "create") {
                const id = `section-${layout.sections.length + 1}`;
                layout.sections.push({ id, name: action.name });
                layout.agentAssignments[action.agentId] = id;
              } else if (action.type === "assign") layout.agentAssignments[action.agentId] = action.sectionId;
              else if (action.type === "delete")
                layout.sections = layout.sections.filter((section: Json) => section.id !== action.sectionId);
              return Effect.succeed(structuredClone(layout));
            }),
          removeAgent: (agentId: string) =>
            Effect.sync(() => {
              sidebarActions.push({ type: "removeAgent", agentId });
              delete layout.agentAssignments[agentId];
              return structuredClone(layout);
            }),
        };

  // The relay ingress.
  const ingressSetup = setup.ingress ?? {};
  let ingressState = ingressSetup.state ?? "online";
  let holds = 0;
  let reconnects = 0;
  const stateListeners = new Set<(state: string) => void>();
  const ingress = {
    acquire: (platform: string) => {
      if (platform === "telegram") holds += 1;
      let released = false;
      return () => {
        if (released) return;
        released = true;
        if (platform === "telegram") holds -= 1;
      };
    },
    state: () => ingressState,
    onState: (listener: (state: string) => void) => {
      stateListeners.add(listener);
      return () => void stateListeners.delete(listener);
    },
    handle: () => undefined,
    telegram: {
      available: () => ingressSetup.telegram ?? false,
      call: (botId: string, method: string, params: Json) =>
        Effect.suspend(() => {
          log.push({ call: "telegram", botId, method, params });
          return ingressSetup.callFails
            ? Effect.fail(new MessagingAdapterError({ cause: new Error("The relay is offline.") }))
            : Effect.succeed({ ok: true, result: true });
        }),
    },
    reconnect: () => {
      reconnects += 1;
    },
    discord: () => Effect.die("unused: discord"),
    onDiscordRoutes: () => () => undefined,
    onLinkedRoutes: () => () => undefined,
  };

  // The drivers: an adapter follows `setup.adapters` of its connection; a transport, that of the connection of its
  // identity's workspace. Direct connections get the same drivers.
  const specOf = (connectionId: string): AdapterSpec => setup.adapters?.[connectionId] ?? {};
  const driver = (platform: string, requiredCredential: string) => ({
    platform,
    requiredCredential,
    createAdapter: (_credentials: Json, options: Json) => {
      const spec = specOf(options.connectionId);
      const identify = spec.identify ?? {};
      return {
        platform,
        identify: () => {
          if (identify.state)
            return Effect.fail(
              new MessagingAdapterError({ cause: new MessagingConnectionError(identify.state as never) }),
            );
          if (identify.error) return Effect.fail(new MessagingAdapterError({ cause: new Error(identify.error) }));
          if (identify.ok) return Effect.succeed(structuredClone(identify.ok));
          const record = records.find((candidate) => candidate.connectionId === options.connectionId);
          return Effect.succeed({
            workspaceId: record?.workspaceId ?? "",
            workspaceName: record?.workspaceName ?? "",
            botUserId: "bot",
            appId: "app",
            missingScopes: [],
          });
        },
        ...(platform === "discord"
          ? {
              roles: () => {
                const list = spec.roles ?? [];
                return Array.isArray(list)
                  ? Effect.succeed(structuredClone(list))
                  : Effect.fail(new MessagingAdapterError({ cause: new DiscordApiError("roles", list.fail) }));
              },
            }
          : {}),
        mention: (id: string) => id,
      };
    },
    createTransport: (_credentials: Json, identity: Json) => {
      const record = records.find(
        (candidate) => candidate.platform === platform && candidate.workspaceId === identity.workspaceId,
      );
      const state = record ? specOf(record.connectionId).transport : undefined;
      return {
        start: (sink: Json) => sink.state(state ?? "connected"),
        reconnect: () => undefined,
        stop: () => Effect.void,
      };
    },
  });
  const drivers = [driver("slack", "botToken"), driver("discord", "guildId"), driver("telegram", "botId")];

  // The direct-mode port.
  const directSetup = setup.direct ?? {};
  const direct = {
    probe: async (platform: string, tokens: Json, place?: string) => {
      log.push({ call: "direct.probe", platform, tokens, place: place ?? null });
      const answer = directSetup.probe?.[platform];
      if (!answer) throw new DirectModeError("platform_error" as never, "No probe.");
      if (answer.$fail) throw new DirectModeError(answer.$fail.code, answer.$fail.message);
      return structuredClone(answer);
    },
    save: async (connectionId: string, platform: string, tokens: Json) => {
      log.push({ call: "direct.save", connectionId, platform, tokens });
      if (directSetup.saveFails) throw new DirectModeError(directSetup.saveFails.code, directSetup.saveFails.message);
    },
    forget: async (connectionId: string) => {
      log.push({ call: "direct.forget", connectionId });
      if (directSetup.forgetFails)
        throw new DirectModeError(directSetup.forgetFails.code, directSetup.forgetFails.message);
      return true;
    },
  };

  // The account and the app ports, as src/main/application-services.ts writes them.
  const hostId = () => (setup.hostId === undefined ? "host-1" : setup.hostId);
  const account = setup.account ?? {};
  const requestAuthorized = (path: string, init: Json, decoder: (value: unknown) => string) =>
    Effect.suspend(() => {
      log.push({ call: "authorize", path, body: JSON.parse(init.body) });
      const answer = account[path];
      if (answer && typeof answer === "object" && answer.$fail)
        return Effect.fail(new MessagingOperationFailed({ cause: failure(answer.$fail) }));
      return Effect.try({
        try: () => decoder(answer === undefined ? null : answer),
        catch: (cause) => new MessagingOperationFailed({ cause }),
      });
    });
  const unlink = (what: string) => (id: string) =>
    Effect.suspend(() => {
      const host = hostId();
      if (!host) return Effect.void;
      log.push({ call: "unlink", what, hostId: host, id });
      const fails = setup.unlinkFails?.[what];
      return fails ? Effect.fail(new MessagingOperationFailed({ cause: failure(fails) })) : Effect.void;
    });
  const openLink = async (url: string) => void log.push({ call: "open", url });
  const service = new MessagingService({
    threads: threads as never,
    agents: agents as never,
    credentials: credentials as never,
    drivers: drivers as never,
    downloadsRoot: "/tmp/codebot-messaging-recorder",
    ingress: ingress as never,
    direct: direct as never,
    ...(sidebar ? { sidebar: sidebar as never } : {}),
    slackOrigin: SLACK_ORIGIN,
    slackApp: {
      authorize: (input: Json) =>
        Effect.suspend(() => {
          const host = hostId();
          if (!host)
            return Effect.fail(
              new SlackConnectFailed({ cause: new Error(sourceText("error.messaging.relayUnavailable")) }),
            );
          return requestAuthorized(
            "/v2/slack/authorize",
            {
              method: "POST",
              headers: { "Content-Type": "application/json" },
              body: JSON.stringify({ hostId: host, ...input }),
            },
            (value) => requiredString(decodeRecord(value, "Slack sign-in"), "authorizeUrl"),
          ).pipe(toSlackConnectFailed);
        }),
      unlink: (workspaceId: string) => unlink("slack")(workspaceId).pipe(toSlackConnectFailed),
      openExternal: openLink,
    } as never,
    discordApp: {
      authorize: (input: Json) =>
        Effect.suspend(() => {
          const host = hostId();
          if (!host)
            return Effect.fail(
              new DiscordConnectFailed({ cause: new Error(sourceText("error.messaging.discordRelayUnavailable")) }),
            );
          return requestAuthorized(
            "/v2/discord/authorize",
            {
              method: "POST",
              headers: { "Content-Type": "application/json" },
              body: JSON.stringify({ hostId: host, ...input }),
            },
            (value) => requiredString(decodeRecord(value, "Discord sign-in"), "authorizeUrl"),
          ).pipe(toDiscordConnectFailed);
        }),
      unlink: (guildId: string) => unlink("discord")(guildId).pipe(toDiscordConnectFailed),
      openExternal: openLink,
    } as never,
    telegramApp: {
      createLink: () =>
        Effect.suspend(() => {
          const host = hostId();
          if (!host)
            return Effect.fail(
              new MessagingOperationFailed({
                cause: new Error(sourceText("error.messaging.telegramRelayUnavailable")),
              }),
            );
          log.push({ call: "telegramLink", hostId: host });
          const answer = setup.telegramLink ?? { botUsername: "CodeBotRelayBot", code: "LINK1234" };
          if (answer.$fail) {
            const cause = failure(answer.$fail);
            const notConfigured = "code" in cause && (cause as Json).code === "telegram_not_configured";
            return Effect.fail(
              new MessagingOperationFailed({
                cause: notConfigured ? new Error(sourceText("error.messaging.telegramServiceUnavailable")) : cause,
              }),
            );
          }
          return Effect.succeed(answer);
        }),
      unlink: (chatId: string) => unlink("telegram")(chatId),
      openExternal: openLink,
    } as never,
  });

  const capabilities = new Set(setup.remote?.capabilities ?? []);
  const answers = setup.remote?.answers ?? {};
  const remoteServers = {
    supportsCapability: (_serverId: string, capability: string) => capabilities.has(capability),
    request: (serverId: string, path: string, decoder: (value: unknown) => unknown, init: Json) => {
      log.push({ call: "remote", serverId, path, method: init?.method ?? "GET", body: init?.body ?? null });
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
  const relayedInstalls = {
    remember: (platform: string, nonce: string, serverId: string) =>
      void log.push({ call: "remember", platform, nonce, serverId }),
  };
  const groups = messagingIpcHandlers({
    messaging: service as never,
    remoteServers: remoteServers as never,
    relayedInstalls: relayedInstalls as never,
    openExternal: openLink,
  });
  const endpoints = IPC_ENDPOINTS.messaging as Record<string, { kind: string; channel: string }>;
  for (const [name, bound] of Object.entries(groups.messaging as Record<string, (channel: string) => void>))
    if (!endpoints[name].channel.includes("whatsapp")) bound(endpoints[name].channel);

  const snapshot = () => ({
    connections: records.map((record) => ({ ...record })),
    roles: Object.fromEntries([...roles.keys()].sort().map((connectionId) => [connectionId, listRoles(connectionId)])),
    credentials: Object.fromEntries([...values.entries()].sort(([a], [b]) => (a < b ? -1 : 1))),
    unreadable: [...unreadable].sort(),
    forgotten: [...forgotten],
    agents: [...agentIds].sort(),
    sidebar: layout === null ? null : structuredClone(layout),
    sidebarActions: [...sidebarActions],
    holds,
    reconnects,
  });
  return { snapshot, log, service };
}

function normalize(value: Json): Json {
  return JSON.parse(
    JSON.stringify(value ?? null, (key, entry) =>
      key === "hostNonce" ? "<nonce>" : key === "hostPublicKey" ? "<key>" : entry,
    ),
  );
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

const settle = () => new Promise((resolve) => setTimeout(resolve, 20));

async function scenario(name: string, setup: Setup, steps: Json[]): Promise<Json> {
  const env = environment(setup);
  const recorded: Json[] = [];
  // The app starts the service before any channel answers: the enabled connections start.
  await Effect.runPromise(env.service.start());
  await settle();
  let state = normalize(env.snapshot());
  recorded.push({ start: true, calls: normalize(env.log.slice(0)), state });
  for (const step of steps) {
    const before = env.log.length;
    const result = await call(step.channel, step.payload);
    // Work the flows left running (a transport's state report) settles first.
    await settle();
    // The state after the step, when it changed (the replay checks every step against the latest one).
    const after = normalize(env.snapshot());
    const changed = JSON.stringify(after) !== JSON.stringify(state);
    state = after;
    recorded.push({
      channel: step.channel,
      payload: step.payload,
      result: normalize(result),
      calls: normalize(env.log.slice(before)),
      ...(changed ? { state: after } : {}),
    });
  }
  await Effect.runPromise(env.service.stop()).catch(() => undefined);
  return { name, setup, steps: recorded };
}

// --- the cases ------------------------------------------------------------------------------------------------------

const SLACK = "messaging-slack-1";
const SLACK_OFF = "messaging-slack-2";
const SLACK_UNREADABLE = "messaging-slack-3";
const SLACK_MISSING = "messaging-slack-4";
const SLACK_INVALID = "messaging-slack-5";
const DISCORD = "messaging-discord-1";
const DISCORD_DIRECT = "messaging-discord-2";
const DISCORD_BROKEN = "messaging-discord-3";
const TELEGRAM = "messaging-telegram-1";
const TELEGRAM_REMOVED = "messaging-telegram-2";
const WHATSAPP = "messaging-wa-1";
const GUILD = "100000000000000001";
const GUILD_DIRECT = "100000000000000002";
const GUILD_BROKEN = "100000000000000003";

const base: Setup = {
  connections: [
    {
      connectionId: SLACK,
      platform: "slack",
      workspaceId: "T0001",
      workspaceName: "Acme",
      botUserId: "UB1",
      appId: "A1",
    },
    { connectionId: SLACK_OFF, platform: "slack", workspaceId: "T0002", workspaceName: "Beta", enabled: false },
    { connectionId: SLACK_UNREADABLE, platform: "slack", workspaceId: "T0003", workspaceName: "Gamma" },
    { connectionId: SLACK_MISSING, platform: "slack", workspaceId: "T0004", workspaceName: "Delta" },
    {
      connectionId: SLACK_INVALID,
      platform: "slack",
      workspaceId: "T0005",
      workspaceName: "Eps",
      lastErrorCode: "invalid_token",
    },
    { connectionId: DISCORD, platform: "discord", workspaceId: GUILD, workspaceName: "Guild One", appId: "D1" },
    { connectionId: DISCORD_DIRECT, platform: "discord", workspaceId: GUILD_DIRECT, workspaceName: "Guild Two" },
    {
      connectionId: DISCORD_BROKEN,
      platform: "discord",
      workspaceId: GUILD_BROKEN,
      workspaceName: "Guild Three",
      lastErrorCode: "sleeping",
    },
    {
      connectionId: TELEGRAM,
      platform: "telegram",
      workspaceId: "-100200",
      workspaceName: "Team chat",
      appId: "7001",
      orchestratorAgentId: "agent-tg",
    },
    {
      connectionId: TELEGRAM_REMOVED,
      platform: "telegram",
      workspaceId: "-100300",
      workspaceName: "Old chat",
      lastErrorCode: "removed",
    },
    { connectionId: WHATSAPP, platform: "whatsapp", workspaceId: "15550001111", workspaceName: "Ann" },
  ],
  credentials: {
    [SLACK]: { botToken: "xoxb-1", botUserId: "UB1", appId: "A1", workspaceId: "T0001" },
    [SLACK_OFF]: { botToken: "xoxb-2", botUserId: "UB2", appId: "A1", workspaceId: "T0002" },
    [SLACK_UNREADABLE]: { botUserId: "UB3" },
    [SLACK_INVALID]: { botToken: "xoxb-5", botUserId: "UB5", appId: "A1", workspaceId: "T0005" },
    [DISCORD]: { guildId: GUILD, guildName: "Guild One", appId: "D1" },
    [DISCORD_DIRECT]: {
      mode: "direct",
      connectionId: DISCORD_DIRECT,
      appId: "D2",
      botUserId: "B2",
      guildId: GUILD_DIRECT,
      guildName: "Guild Two",
    },
    [DISCORD_BROKEN]: { guildName: "Guild Three" },
    [TELEGRAM]: { botId: "7001", chatId: "-100200", chatTitle: "Team chat" },
    [TELEGRAM_REMOVED]: { botId: "7001" },
    [WHATSAPP]: { whatsappStoreKey: "a2V5", storeId: "store-1" },
  },
  roles: { [DISCORD]: [{ id: "111", name: "Admins" }] },
  agents: ["agent-tg", "agent-other"],
  hostId: "host-1",
  account: {
    "/v2/slack/authorize": { authorizeUrl: "https://slack.com/oauth/v2/authorize?client_id=1" },
    "/v2/discord/authorize": { authorizeUrl: "https://discord.com/oauth2/authorize?client_id=2" },
  },
  ingress: { state: "online", telegram: true },
};
const with_ = (extra: Setup): Setup => ({ ...base, ...extra });
const local = (channel: string, payload?: Json) => ({ channel, payload: payload === undefined ? null : payload });
const host = (channel: string, payload: Json, serverId = "local") => ({ channel, payload: { serverId, payload } });
const S = (workspaceId: string, extra: Json = {}) => ({ workspaceId, ...extra });

const decodeCorpus: Json[] = [
  // The overviews, the connects of Slack and Discord and the direct mode check take no payload.
  local("messaging:get-slack-overview", { anything: 1 }),
  local("messaging:get-discord-overview", "x"),
  local("messaging:get-telegram-overview", []),
  local("messaging:get-direct-mode", 7),
  ...[
    null,
    {},
    { workspaceId: "" },
    { workspaceId: "   " },
    { workspaceId: 5 },
    { workspaceId: "x".repeat(129) },
  ].flatMap((payload) => [
    local("messaging:disconnect-slack-workspace", payload),
    local("messaging:reconnect-discord-guild", payload),
    local("messaging:get-discord-access", payload),
    local("messaging:disconnect-telegram-chat", payload),
  ]),
  ...[null, { workspaceId: "T0001" }, { workspaceId: "T0001", enabled: "true" }, { enabled: true }].flatMap(
    (payload) => [local("messaging:set-slack-enabled", payload), local("messaging:set-telegram-enabled", payload)],
  ),
  ...[
    null,
    {},
    { workspaceId: "T9", provider: "nope" },
    { workspaceId: "T9", model: 5 },
    { workspaceId: "T9", reasoningEffort: "extreme" },
    { workspaceId: "T9", model: "" },
    { provider: "claude" },
  ].map((payload) => local("messaging:add-slack-orchestrator", payload)),
  ...[null, "x", { provider: "nope" }, { model: 5 }].map((payload) =>
    local("messaging:add-telegram-orchestrator", payload),
  ),
  ...[
    null,
    { workspaceId: GUILD },
    { workspaceId: GUILD, allowedRoles: "x" },
    { workspaceId: GUILD, allowedRoles: [{ id: "x1", name: "A" }] },
    { workspaceId: GUILD, allowedRoles: [{ id: "1", name: "x".repeat(101) }] },
    {
      workspaceId: GUILD,
      allowedRoles: [
        { id: "1", name: "A" },
        { id: "1", name: "B" },
      ],
    },
    { workspaceId: GUILD, allowedRoles: Array.from({ length: 51 }, (_, index) => ({ id: `${index + 1}`, name: "R" })) },
    { allowedRoles: [] },
  ].map((payload) => local("messaging:set-discord-access", payload)),
  ...[null, {}, { place: "channel" }, { place: null }, "group"].map((payload) =>
    local("messaging:connect-telegram-chat", payload),
  ),
  ...[
    null,
    {},
    { platform: "whatsapp", botToken: "x" },
    { platform: "slack" },
    { platform: "slack", botToken: "" },
    { platform: "slack", botToken: 5 },
    { platform: "slack", botToken: "x".repeat(4097) },
    { platform: "slack", botToken: "xoxb-1", appToken: 5 },
    { platform: "discord", botToken: "t", place: 5 },
    { platform: "discord", botToken: "t", place: "x".repeat(65) },
  ].flatMap((payload) => [local("messaging:probe-direct", payload), local("messaging:connect-direct", payload)]),
  // The scope of the host channels is read before the payload.
  { channel: "messaging:host-overview", payload: "x" },
  { channel: "messaging:host-overview", payload: {} },
  { channel: "messaging:host-overview", payload: { serverId: "   " } },
  { channel: "messaging:host-overview", payload: { serverId: "s".repeat(129) } },
  host("messaging:host-overview", { platform: "whatsapp" }),
  host("messaging:host-overview", { platform: 5 }),
  host("messaging:host-overview", null),
  host("messaging:host-connect", { platform: "slack" }),
  host("messaging:host-connect", { platform: "telegram", place: "nowhere" }),
  host("messaging:host-disconnect", { platform: "slack" }),
  host("messaging:host-disconnect", { workspaceId: "T0001" }),
  host("messaging:host-reconnect", { platform: "whatsapp", workspaceId: "1" }),
  host("messaging:host-set-enabled", { platform: "slack", workspaceId: "T0001" }),
  host("messaging:host-add-orchestrator", { platform: "slack" }),
  host("messaging:host-add-orchestrator", { platform: "slack", workspaceId: 5 }),
  host("messaging:host-get-discord-access", {}),
  host("messaging:host-list-discord-roles", { workspaceId: "" }),
  host("messaging:host-set-discord-access", { workspaceId: GUILD }),
  host("messaging:host-overview", { platform: "x" }, "remote-1"),
  host("messaging:host-set-discord-access", { workspaceId: GUILD, allowedRoles: [{ id: "a" }] }, "remote-1"),
];

const scenarios: Json[] = [];

scenarios.push(await scenario("decode", base, decodeCorpus));

scenarios.push(
  await scenario(
    "unreadable",
    with_({
      credentials: {},
      unreadable: [SLACK, DISCORD, TELEGRAM],
      direct: {
        probe: {
          slack: {
            botUserId: "UB7",
            botName: "codebot",
            appId: "A7",
            places: [],
            place: { id: "T0007", name: "Seven", kind: "workspace" },
            missingScopes: [],
          },
        },
      },
    }),
    [
      local("messaging:get-slack-overview"),
      local("messaging:get-discord-overview"),
      local("messaging:set-slack-enabled", S("T0001", { enabled: true })),
      local("messaging:get-slack-overview"),
      local("messaging:disconnect-slack-workspace", S("T0001")),
      local("messaging:get-slack-overview"),
      local("messaging:get-telegram-overview"),
      local("messaging:connect-direct", { platform: "slack", botToken: "xoxb-7", appToken: "xapp-7" }),
      local("messaging:get-slack-overview"),
      local("messaging:get-discord-overview"),
    ],
  ),
);

scenarios.push(
  await scenario("overview", base, [
    local("messaging:get-slack-overview"),
    local("messaging:get-discord-overview"),
    local("messaging:get-telegram-overview"),
    host("messaging:host-overview", { platform: "slack" }),
    host("messaging:host-overview", { platform: "discord" }),
    host("messaging:host-overview", { platform: "telegram" }),
    local("messaging:get-direct-mode"),
  ]),
);

scenarios.push(
  await scenario(
    "enable",
    with_({
      adapters: {
        [SLACK_OFF]: {
          identify: {
            ok: {
              workspaceId: "T0002",
              workspaceName: "Beta Renamed",
              botUserId: "UB2",
              appId: "A1",
              missingScopes: ["chat:write"],
            },
          },
        },
        [DISCORD]: { identify: { state: "invalid_token" } },
        [SLACK_INVALID]: { identify: { error: "The network is down." } },
        [SLACK]: { transport: "not_linked" },
      },
    }),
    [
      local("messaging:set-slack-enabled", S("T0002", { enabled: true })),
      local("messaging:get-slack-overview"),
      local("messaging:set-slack-enabled", S("T0002", { enabled: false })),
      local("messaging:get-slack-overview"),
      local("messaging:set-slack-enabled", S("T0004", { enabled: true })),
      local("messaging:set-telegram-enabled", S("-100300", { enabled: true })),
      local("messaging:set-discord-enabled", S("999", { enabled: true })),
      local("messaging:set-discord-enabled", S(GUILD, { enabled: true })),
      local("messaging:get-discord-overview"),
      local("messaging:set-discord-enabled", S(GUILD_BROKEN, { enabled: true })),
      local("messaging:get-discord-overview"),
      local("messaging:reconnect-slack-workspace", S("T0005")),
      local("messaging:get-slack-overview"),
      local("messaging:set-slack-enabled", S("T0001", { enabled: true })),
      local("messaging:get-slack-overview"),
      local("messaging:reconnect-slack-workspace", S("T0001")),
      local("messaging:reconnect-discord-guild", S(GUILD)),
      local("messaging:reconnect-telegram-chat", S("-100300")),
      local("messaging:reconnect-telegram-chat", S("-100200")),
      local("messaging:get-telegram-overview"),
      host("messaging:host-set-enabled", { platform: "telegram", workspaceId: "-100200", enabled: false }),
      host("messaging:host-reconnect", { platform: "slack", workspaceId: "T0002" }),
      local("messaging:get-slack-overview"),
    ],
  ),
);

scenarios.push(
  await scenario("connect", with_({}), [
    local("messaging:connect-slack-workspace"),
    local("messaging:connect-discord-guild", { ignored: true }),
    host("messaging:host-connect", { platform: "slack", place: null }),
    host("messaging:host-connect", { platform: "discord", place: "direct" }),
  ]),
);

scenarios.push(
  await scenario(
    "connect-failures",
    with_({
      hostId: null,
    }),
    [local("messaging:connect-slack-workspace"), local("messaging:connect-discord-guild")],
  ),
);

scenarios.push(
  await scenario(
    "authorize-answers",
    with_({
      account: {
        "/v2/slack/authorize": { authorizeUrl: 5 },
        "/v2/discord/authorize": "nope",
      },
    }),
    [local("messaging:connect-slack-workspace"), local("messaging:connect-discord-guild")],
  ),
);

scenarios.push(
  await scenario(
    "authorize-failure",
    with_({
      account: {
        "/v2/slack/authorize": { $fail: { message: "Sign in to CodeBot first.", reference: "http/401/unauthorized" } },
        "/v2/discord/authorize": { $fail: { message: "The account service is down." } },
      },
    }),
    [local("messaging:connect-slack-workspace"), local("messaging:connect-discord-guild")],
  ),
);

scenarios.push(
  await scenario(
    "orchestrator",
    with_({ sidebar: { sections: [{ id: "people", name: "People" }], agentAssignments: {} } }),
    [
      local("messaging:add-slack-orchestrator", S("T0001")),
      local("messaging:get-slack-overview"),
      local("messaging:add-slack-orchestrator", S("T0002", { provider: "claude" })),
      local("messaging:add-slack-orchestrator", S("T9999")),
      local("messaging:add-discord-orchestrator", {
        workspaceId: GUILD,
        provider: "claude",
        model: "claude-opus-4[1m]",
        reasoningEffort: "high",
      }),
      local("messaging:get-discord-overview"),
      local("messaging:add-telegram-orchestrator", {}),
      host("messaging:host-add-orchestrator", { platform: "discord", workspaceId: null }),
      host("messaging:host-add-orchestrator", { platform: "telegram", workspaceId: "-100200" }),
    ],
  ),
);

scenarios.push(
  await scenario("orchestrator-without-sidebar", with_({ sidebar: false, agents: ["agent-other"] }), [
    local("messaging:add-discord-orchestrator", S(GUILD)),
    local("messaging:add-telegram-orchestrator", { model: "gpt-5" }),
    local("messaging:get-telegram-overview"),
  ]),
);

scenarios.push(
  await scenario("orchestrator-sidebar-fails", with_({ sidebarFails: true }), [
    local("messaging:add-slack-orchestrator", S("T0001", { reasoningEffort: "low" })),
  ]),
);

const owned = (record: Json, agentId: string) => ({ ...record, orchestratorAgentId: agentId });
const ownedConnections = base.connections!.map((record: Json) =>
  record.connectionId === SLACK
    ? owned(record, "agent-slack")
    : record.connectionId === DISCORD
      ? owned(record, "agent-discord")
      : record.connectionId === SLACK_OFF
        ? owned(record, "agent-shared")
        : record.connectionId === SLACK_INVALID
          ? owned(record, "agent-shared")
          : record,
);
const withOwners = (extra: Setup): Setup =>
  with_({
    connections: ownedConnections,
    agents: ["agent-tg", "agent-slack", "agent-discord", "agent-shared", "agent-chat"],
    sidebar: {
      sections: [{ id: "section-int", name: sourceText("status.messaging.integrationsSection") }],
      agentAssignments: { "agent-slack": "section-int", "agent-discord": "section-int", "agent-tg": "section-int" },
    },
    ...extra,
  });

scenarios.push(
  await scenario("disconnect", withOwners({}), [
    local("messaging:disconnect-slack-workspace", S("T0001")),
    local("messaging:get-slack-overview"),
    local("messaging:disconnect-slack-workspace", S("T0002")),
    local("messaging:disconnect-slack-workspace", S("T7777")),
    local("messaging:disconnect-discord-guild", S(GUILD)),
    local("messaging:disconnect-discord-guild", S(GUILD_DIRECT)),
    local("messaging:get-discord-overview"),
    local("messaging:disconnect-telegram-chat", S("-100200")),
    local("messaging:disconnect-telegram-chat", S("-100300")),
    local("messaging:disconnect-telegram-chat", S("-1")),
    local("messaging:get-telegram-overview"),
  ]),
);

scenarios.push(
  await scenario(
    "disconnect-failures",
    withOwners({
      busy: ["agent-slack"],
      slack: { ok: false, error: "invalid_auth" },
      unlinkFails: {
        discord: { message: "The relay is down.", reference: "http/502" },
        telegram: { message: "Gone." },
      },
      ingress: { state: "connecting", telegram: false, callFails: true },
      direct: { forgetFails: { code: "secret_storage_unavailable", message: "The key store is locked." } },
      chatIds: ["agent-chat"],
    }),
    [
      local("messaging:disconnect-slack-workspace", S("T0001")),
      local("messaging:disconnect-slack-workspace", S("T0005")),
      local("messaging:disconnect-discord-guild", S(GUILD)),
      local("messaging:disconnect-discord-guild", S(GUILD_DIRECT)),
      local("messaging:disconnect-telegram-chat", S("-100200")),
      host("messaging:host-disconnect", { platform: "slack", workspaceId: "T0002" }),
    ],
  ),
);

scenarios.push(
  await scenario("disconnect-slack-down", withOwners({ slack: { $status: 500 }, hostId: null }), [
    local("messaging:disconnect-slack-workspace", S("T0001")),
    local("messaging:disconnect-discord-guild", S(GUILD)),
  ]),
);

scenarios.push(
  await scenario(
    "discord-access",
    with_({
      adapters: {
        [DISCORD]: {
          roles: [
            { id: "1", name: "Admins" },
            { id: "2", name: `${"a".repeat(99)}😀tail` },
            { id: "3", name: "b".repeat(120) },
          ],
        },
      },
    }),
    [
      local("messaging:get-discord-access", S(GUILD)),
      local("messaging:list-discord-roles", S(GUILD)),
      local(
        "messaging:set-discord-access",
        S(GUILD, {
          allowedRoles: [
            { id: "2", name: "Two" },
            { id: "3", name: "Three" },
          ],
        }),
      ),
      local("messaging:get-discord-access", S(GUILD)),
      local("messaging:set-discord-enabled", S(GUILD, { enabled: true })),
      local("messaging:list-discord-roles", S(GUILD)),
      host("messaging:host-list-discord-roles", S(GUILD)),
      host("messaging:host-get-discord-access", S(GUILD)),
      host("messaging:host-set-discord-access", S(GUILD, { allowedRoles: [] })),
      local("messaging:get-discord-access", S("123")),
      local("messaging:list-discord-roles", S("123")),
      local("messaging:set-discord-access", S("123", { allowedRoles: [] })),
    ],
  ),
);

scenarios.push(
  await scenario("discord-roles-refused", with_({ adapters: { [DISCORD]: { roles: { fail: "invalid_request" } } } }), [
    local("messaging:set-discord-enabled", S(GUILD, { enabled: true })),
    local("messaging:list-discord-roles", S(GUILD)),
  ]),
);

scenarios.push(
  await scenario("discord-roles-failed", with_({ adapters: { [DISCORD]: { roles: { fail: "unavailable" } } } }), [
    local("messaging:set-discord-enabled", S(GUILD, { enabled: true })),
    local("messaging:list-discord-roles", S(GUILD)),
  ]),
);

scenarios.push(
  await scenario("telegram-link", with_({ telegramLink: { botUsername: "Code_Bot", code: "AbC-123_x" } }), [
    local("messaging:connect-telegram-chat", { place: "group" }),
    local("messaging:connect-telegram-chat", { place: "direct" }),
    host("messaging:host-connect", { platform: "telegram", place: null }),
    host("messaging:host-connect", { platform: "telegram", place: "direct" }),
  ]),
);

scenarios.push(
  await scenario(
    "telegram-link-signed-out",
    with_({ hostId: null, ingress: { state: "connecting", telegram: false } }),
    [local("messaging:connect-telegram-chat", { place: "group" })],
  ),
);

scenarios.push(
  await scenario(
    "telegram-link-not-configured",
    with_({
      ingress: { state: "connecting", telegram: false },
      telegramLink: { $fail: { message: "Telegram is not set up.", code: "telegram_not_configured", status: 503 } },
    }),
    [local("messaging:connect-telegram-chat", { place: "direct" })],
  ),
);

scenarios.push(
  await scenario(
    "telegram-link-failed",
    with_({
      ingress: { state: "connecting", telegram: false },
      telegramLink: { $fail: { message: "Too many links.", reference: "http/429/rate_limited" } },
    }),
    [local("messaging:connect-telegram-chat", { place: "group" })],
  ),
);

scenarios.push(
  await scenario("telegram-online-without-route", with_({ ingress: { state: "online", telegram: false } }), [
    local("messaging:connect-telegram-chat", { place: "group" }),
  ]),
);

// 257 UTF-16 units whose cut at 256 ends a whole character (a cut inside a surrogate pair makes a lone surrogate
// in JavaScript, which Rust strings cannot hold).
const longName = `${"n".repeat(254)}😀x`;
// The places a probe keeps: an id of 1 to 64 units (the cap of 10 000 places is a unit test of src/ipc.rs).
const manyPlaces = Array.from({ length: 6 }, (_, index) => ({
  id: index === 0 ? "" : index === 1 ? "x".repeat(65) : index === 5 ? "y".repeat(64) : `p${index}`,
  name: index === 2 ? longName : `Place ${index}`,
  kind: index === 3 ? "k".repeat(70) : "text",
}));
scenarios.push(
  await scenario(
    "direct",
    with_({
      direct: {
        probe: {
          slack: {
            botUserId: "UB9",
            botName: "codebot",
            appId: "A9",
            places: [],
            place: { id: "T0009", name: "Nine", kind: "workspace" },
            missingScopes: Array.from({ length: 40 }, (_, index) => (index === 0 ? "s".repeat(70) : `scope:${index}`)),
          },
          discord: {
            botUserId: "B9",
            botName: longName,
            appId: "D9",
            places: manyPlaces,
            place: { id: "200000000000000009", name: longName, kind: "guild" },
            missingScopes: [],
          },
          telegram: {
            botUserId: "8001",
            botName: "my_bot",
            appId: "8001",
            places: [{ id: "-100900", name: "Chat", kind: "supergroup" }],
            missingScopes: [],
          },
        },
      },
      adapters: { "messaging-new-1": {}, "messaging-new-2": { identify: { state: "invalid_token" } } },
    }),
    [
      local("messaging:get-direct-mode"),
      local("messaging:probe-direct", { platform: "slack", botToken: "xoxb-9", appToken: "xapp-9" }),
      local("messaging:probe-direct", {
        platform: "discord",
        botToken: "d.t.9",
        appToken: "",
        place: "200000000000000009",
      }),
      local("messaging:probe-direct", { platform: "telegram", botToken: "8001:abc" }),
      local("messaging:connect-direct", { platform: "telegram", botToken: "8001:abc" }),
      local("messaging:connect-direct", { platform: "discord", botToken: "d.t.9", place: "200000000000000009" }),
      local("messaging:get-discord-overview"),
      local("messaging:connect-direct", { platform: "slack", botToken: "xoxb-9", appToken: "xapp-9" }),
      local("messaging:get-slack-overview"),
      local("messaging:disconnect-slack-workspace", S("T0009")),
      local("messaging:get-slack-overview"),
    ],
  ),
);

scenarios.push(
  await scenario(
    "direct-failures",
    with_({
      direct: {
        probe: {
          slack: { $fail: { code: "invalid_token", message: "Slack refused the token." } },
          discord: { $fail: { code: "rate_limited", message: `Wait ${"x".repeat(1200)}` } },
          telegram: {
            botUserId: "8001",
            botName: "my_bot",
            appId: "8001",
            places: [],
            place: { id: "-100200", name: "", kind: "group" },
            missingScopes: [],
          },
        },
        saveFails: { code: "secret_storage_unavailable", message: "The key store is locked." },
      },
    }),
    [
      local("messaging:probe-direct", { platform: "slack", botToken: "xoxb-1" }),
      local("messaging:connect-direct", { platform: "slack", botToken: "xoxb-1" }),
      local("messaging:probe-direct", { platform: "discord", botToken: "d" }),
      local("messaging:connect-direct", { platform: "telegram", botToken: "8001:abc", place: "-100200" }),
      local("messaging:get-telegram-overview"),
    ],
  ),
);

const remoteSlack = {
  workspaceId: "T1",
  platform: "slack",
  enabled: true,
  state: "connected",
  workspaceName: "Remote",
  botUserId: null,
  missingScopes: [],
  retryAt: null,
  credentials: "saved",
  orchestratorAgentId: null,
};
scenarios.push(
  await scenario(
    "remote",
    with_({
      remote: {
        capabilities: ["connectors-v1", "discord-access-v1"],
        answers: {
          "/v1/admin/connectors/messaging/overview": {
            connections: [
              remoteSlack,
              { ...remoteSlack, workspaceId: "T2", state: "dozing", credentials: 3, mode: "direct" },
            ],
          },
          "/v1/admin/connectors/messaging/connect": {
            url: "https://slack.com:443/oauth/v2/authorize?a=1",
            nonce: "n1",
          },
          "/v1/admin/connectors/messaging/reconnect": { url: "https://t.me/CodeBot?startgroup=x", nonce: "n2" },
          "/v1/admin/connectors/messaging/disconnect": { anything: true },
          "/v1/admin/connectors/messaging/enabled": null,
          "/v1/admin/connectors/messaging/orchestrator": { agentId: "a1", sectionId: null },
          "/v1/admin/connectors/discord/access": { allowedRoles: [{ id: "1", name: "Admins" }] },
          "/v1/admin/connectors/discord/roles": {
            roles: [
              { id: "1", name: "Admins" },
              { id: "2", name: "Mods" },
            ],
          },
          "/v1/admin/connectors/discord/access/update": { allowedRoles: [] },
        },
      },
    }),
    [
      host("messaging:host-overview", { platform: "slack" }, "remote-1"),
      host("messaging:host-connect", { platform: "slack", place: null }, "remote-1"),
      host("messaging:host-connect", { platform: "telegram", place: "group" }, "remote-1"),
      host("messaging:host-reconnect", { platform: "telegram", workspaceId: "-5" }, "remote-1"),
      host("messaging:host-disconnect", { platform: "discord", workspaceId: "9" }, "remote-1"),
      host("messaging:host-set-enabled", { platform: "slack", workspaceId: "T1", enabled: false }, "remote-1"),
      host("messaging:host-add-orchestrator", { platform: "slack", workspaceId: "T1" }, "remote-1"),
      host("messaging:host-add-orchestrator", { platform: "telegram", workspaceId: null }, "remote-1"),
      host("messaging:host-get-discord-access", { workspaceId: "9" }, "remote-1"),
      host("messaging:host-list-discord-roles", { workspaceId: "9" }, "remote-1"),
      host(
        "messaging:host-set-discord-access",
        { workspaceId: "9", allowedRoles: [{ id: "1", name: "Admins" }] },
        "remote-1",
      ),
    ],
  ),
);

scenarios.push(
  await scenario(
    "remote-refusals",
    with_({
      remote: {
        capabilities: ["connectors-v1"],
        answers: {
          "/v1/admin/connectors/messaging/overview": { connections: [{ ...remoteSlack, workspaceName: 7 }] },
          "/v1/admin/connectors/messaging/connect": { url: "https://evil.example/oauth", nonce: null },
          "/v1/admin/connectors/messaging/reconnect": { url: null, nonce: "n3" },
          "/v1/admin/connectors/messaging/disconnect": {
            $fail: { status: 403, message: "Not an admin.", code: "forbidden" },
          },
          "/v1/admin/connectors/messaging/orchestrator": { agentId: "", sectionId: null },
          "/v1/admin/connectors/messaging/enabled": { $fail: { status: 500, message: "Down." } },
        },
      },
    }),
    [
      host("messaging:host-overview", { platform: "slack" }, "remote-1"),
      host("messaging:host-connect", { platform: "discord", place: null }, "remote-1"),
      host("messaging:host-reconnect", { platform: "slack", workspaceId: "T1" }, "remote-1"),
      host("messaging:host-disconnect", { platform: "slack", workspaceId: "T1" }, "remote-1"),
      host("messaging:host-set-enabled", { platform: "slack", workspaceId: "T1", enabled: true }, "remote-1"),
      host("messaging:host-add-orchestrator", { platform: "discord", workspaceId: "9" }, "remote-1"),
      host("messaging:host-get-discord-access", { workspaceId: "9" }, "remote-1"),
      host("messaging:host-list-discord-roles", { workspaceId: "9" }, "remote-1"),
    ],
  ),
);

scenarios.push(
  await scenario("remote-unsupported", base, [
    host("messaging:host-overview", { platform: "telegram" }, "remote-1"),
    host("messaging:host-set-discord-access", { workspaceId: "9", allowedRoles: [] }, "remote-1"),
  ]),
);

slackServer.stop(true);
writeFileSync(join(out, "messaging-ipc.json"), `${JSON.stringify({ channels: CHANNELS, scenarios }, null, 2)}\n`);
console.log(`recorded ${scenarios.length} scenarios`);
process.exit(0);
