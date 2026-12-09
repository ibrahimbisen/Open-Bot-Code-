// biome-ignore-all lint: fixture recorder script, run by hand with bun; it feeds loose values to the code under test.
// Records tests/fixtures/service-loop.json from the REAL TypeScript MessagingService: each scenario drives the service
// through fake threads, agents, credentials and a logging adapter, and keeps the log of what the service did
// (adapter calls, thread and agent calls with effects, store changes, outbound answers, the connection state).
// tests/service_loop.rs runs the same scenarios against the Rust loop and compares the logs.
//   ~/Developer/heavy-lock.sh ~/.bun/bin/bun crates/messaging/tools/record-service-loop.ts
// (record-service.ts runs it at its end, so one run records both fixtures.)
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { sourceText } from "@codebot/i18n";
import { Effect } from "effect";
import { MessagingService } from "../../../src/backend/messaging/messaging-service";
import {
  DiscordApiError,
  MessagingAdapterError,
  MessagingConnectionError,
  TelegramCallError,
} from "../../../src/backend/messaging/messaging-types";
import { SlackApiError } from "../../../src/backend/messaging/slack/slack-web-api";

type Json = any;

const out = join(dirname(fileURLToPath(import.meta.url)), "..", "tests", "fixtures");
mkdirSync(out, { recursive: true });

const TOKEN = /^[0-9a-f]{32}$/;

/** Tokens become <token1>, <token2>... in the order they appear; staging paths become <staging>. */
function normalize(value: Json, tokens: Map<string, string>, root: string): Json {
  if (typeof value === "string") {
    if (TOKEN.test(value)) {
      if (!tokens.has(value)) tokens.set(value, `<token${tokens.size + 1}>`);
      return tokens.get(value);
    }
    if (value.startsWith(root)) {
      const rest = value.slice(root.length).replace(/\\/g, "/");
      return `<staging>${rest.replace(/^\/[^/]+/, "")}`;
    }
    return value;
  }
  if (Array.isArray(value)) return value.map((item) => normalize(item, tokens, root));
  if (value && typeof value === "object") {
    const object: Record<string, Json> = {};
    for (const [key, item] of Object.entries(value))
      if (item !== undefined) object[key] = normalize(item, tokens, root);
    return object;
  }
  return value === undefined ? null : value;
}

function resolveTokens(value: Json, tokens: Map<string, string>): Json {
  if (typeof value === "string" && /^<token\d+>$/.test(value)) {
    for (const [real, name] of tokens) if (name === value) return real;
    return value;
  }
  if (Array.isArray(value)) return value.map((item) => resolveTokens(item, tokens));
  if (value && typeof value === "object")
    return Object.fromEntries(Object.entries(value).map(([key, item]) => [key, resolveTokens(item, tokens)]));
  return value;
}

function errorOf(spec: Json): unknown {
  switch (spec.kind) {
    case "slack":
      return new SlackApiError(spec.method ?? "chat.postMessage", spec.code);
    case "discord":
      return new DiscordApiError(spec.op ?? "createMessage", spec.code);
    case "telegram":
      return new TelegramCallError(spec.errorCode, spec.description, null);
    case "connection":
      return new MessagingConnectionError(spec.state);
    default:
      return new Error(spec.message);
  }
}

const flush = async () => {
  for (let i = 0; i < 8; i++) await new Promise((resolve) => setTimeout(resolve, 2));
};

async function run(scenario: Json): Promise<Json[]> {
  const log: Json[] = [];
  const tokens = new Map<string, string>();
  const root = mkdtempSync(join(tmpdir(), "codebot-loop-"));
  const note = (...entry: Json[]) => log.push(normalize(entry, tokens, root));
  const platform = scenario.platform;
  const records = new Map<string, Json>([[scenario.connection.connectionId, { ...scenario.connection, platform }]]);
  const links: Json[] = [...(scenario.links ?? [])];
  const linkById = (id: string) => links.find((link) => link.linkId === id) ?? null;
  const pings: Json[] = [...(scenario.pings ?? [])];
  const store = {
    connections: () => [...records.values()],
    connection: (id: string) => records.get(id) ?? null,
    connectionForWorkspace: (p: string, w: string) =>
      [...records.values()].find((record) => record.platform === p && record.workspaceId === w) ?? null,
    updateConnection: (id: string, patch: Json) => {
      note("updateConnection", id, patch);
      const record = records.get(id);
      if (record) records.set(id, { ...record, ...patch });
    },
    allowedRoles: () => scenario.allowedRoles ?? [],
    pings: (c: string, ch: string, tk: string) =>
      pings
        .filter((ping) => ping.connectionId === c && ping.platformChannelId === ch && ping.threadKey === tk)
        .map(({ userId, agentId, text, createdAt }) => ({ userId, agentId, text, createdAt })),
    savePings: (input: Json) => note("savePings", input),
    linkByKey: (c: string, ch: string, tk: string) =>
      links.find((link) => link.connectionId === c && link.platformChannelId === ch && link.threadKey === tk) ?? null,
    linkForThread: (threadId: string) => links.find((link) => link.threadId === threadId) ?? null,
    link: (id: string) => linkById(id),
  };
  const queue = (list: Json[] | undefined) => {
    const items = [...(list ?? [])];
    return () => items.shift();
  };
  const threadsScript = scenario.threads ?? {};
  const nextReceive = queue(threadsScript.receive);
  const nextStop = queue(threadsScript.stop);
  const nextMention = queue(threadsScript.mention);
  let activityListener: (activity: Json) => void = () => undefined;
  let contextSource: Json = null;
  let historySource: Json = null;
  let outbound: Json = null;
  const mention = (kind: string) => (input: Json) =>
    Effect.sync(() => {
      const { receivedAt: _, ...rest } = input;
      note("mention", kind, rest);
      return nextMention() ?? "none";
    });
  const threads = {
    store,
    history: { forget: () => undefined, prune: () => [] },
    onActivity: (listener: Json) => {
      activityListener = listener;
      return () => undefined;
    },
    // The service clears its sources when it stops; the recorder keeps the last ones, so a step after `stop`
    // records what they answer without a live connection.
    setContextSource: (source: Json) => {
      contextSource = source ?? contextSource;
    },
    setOwnerPostSource: () => undefined,
    setHistorySource: (source: Json) => {
      historySource = source ?? historySource;
    },
    setOutbound: (value: Json) => {
      outbound = value ?? outbound;
    },
    receive: (input: Json) =>
      Effect.sync(() => {
        note("receive", input);
        const result = nextReceive() ?? { status: "duplicate" };
        if (!result.linkId) return result;
        const link = linkById(result.linkId) ?? scenario.newLinks?.[result.linkId];
        if (!linkById(result.linkId)) links.push(link);
        return result.status === "busy"
          ? { status: "busy", link }
          : { status: "queued", link, deliveryId: "d1", waiting: result.waiting };
      }),
    stop: (linkId: string, authorId: string) =>
      Effect.sync(() => {
        note("stopLink", linkId, authorId);
        return nextStop() ?? false;
      }),
    workflowMention: mention("discord"),
    workflowTelegramMention: mention("telegram"),
    slackWorkflowMention: mention("slack"),
    received: (key: string) => (threadsScript.received ?? []).includes(key),
    isPending: (linkId: string, messageId: string) => (threadsScript.pending ?? []).includes(`${linkId}:${messageId}`),
    runningOrigin: (linkId: string) => {
      const origin = threadsScript.runningOrigin?.[linkId];
      return origin ? { turnId: "t1", origin } : null;
    },
    teammateRequest: (agentId: string, turnId: string) => {
      const request = threadsScript.teammateRequest?.[`${agentId}:${turnId}`];
      return request ? { link: linkById(request.linkId), origin: request.origin } : null;
    },
    awaitsTeammate: (linkId: string) => (threadsScript.awaitsTeammate ?? []).includes(linkId),
    recordPings: (input: Json) =>
      Effect.sync(() => {
        const { connectionId, platformChannelId, threadKey } = input;
        if (
          store.linkByKey(connectionId, platformChannelId, threadKey) &&
          !store.pings(connectionId, platformChannelId, threadKey).length
        )
          return;
        store.savePings({ ...input, text: input.text.slice(0, 4_000) });
      }),
    noteUndelivered: (linkId: string, text: string) => note("noteUndelivered", linkId, text),
  };
  let agentListener: (event: Json) => void = () => undefined;
  const agents = {
    listAgents: () => scenario.agents ?? [],
    respondToApproval: (input: Json) => {
      note("respondToApproval", input.requestId, input.decision);
      return threadsScript.respondFails ? Effect.fail(new Error("gone") as never) : Effect.void;
    },
    approvalExecutionThreadId: (requestId: Json) => scenario.executionThreads?.[String(requestId)],
    onEvent: (listener: Json) => {
      agentListener = listener;
      return () => undefined;
    },
    createAgentProfile: () => Effect.die("unused"),
    createMemory: () => undefined,
    ensureDeletable: () => Effect.void,
    deleteAgent: () => Effect.void,
    sidebarChatIds: () => new Set<string>(),
  };
  const values = new Map<string, Record<string, string>>();
  if (scenario.credentials) values.set(scenario.connection.connectionId, { ...scenario.credentials });
  const credentials = {
    keys: () => [...values.keys()],
    status: (id: string) => (values.has(id) ? "saved" : "missing"),
    get: (id: string) => values.get(id) ?? null,
    set: (id: string, value: Record<string, string>) =>
      Effect.sync(() => {
        note("setCredentials", id, value);
        values.set(id, value);
      }),
    clear: (id: string) => Effect.sync(() => void values.delete(id)),
    retain: () => Effect.void,
  };
  const script = scenario.adapter ?? {};
  const failures: Record<string, Json[]> = Object.fromEntries(
    Object.entries(script.fail ?? {}).map(([method, list]) => [method, [...(list as Json[])]]),
  );
  const fail = (method: string) => {
    const spec = failures[method]?.shift();
    return spec ? Effect.fail(new MessagingAdapterError({ cause: errorOf(spec) })) : null;
  };
  let nextId = 0;
  const id = (prefix: string) => `${prefix}${++nextId}`;
  const adapter: Json = {
    platform,
    identify: () =>
      scenario.identityFail
        ? Effect.fail(new MessagingAdapterError({ cause: errorOf(scenario.identityFail) }))
        : Effect.succeed(scenario.identity),
    post: (target: Json, body: Json) => {
      note("post", target, body);
      return fail("post") ?? Effect.succeed(id("m"));
    },
    edit: (target: Json, messageId: string, body: Json) => {
      note("edit", target, messageId, body);
      return fail("edit") ?? Effect.succeed(script.editIds?.[messageId] ?? messageId);
    },
    postPrivate: (target: Json, userId: string, text: string, replyHandle?: string) => {
      note("postPrivate", target, userId, text, replyHandle ?? null);
      return fail("postPrivate") ?? Effect.void;
    },
    react: (target: Json, messageId: string, reaction: string, on: boolean) => {
      note("react", target, messageId, reaction, on);
      return fail("react") ?? Effect.void;
    },
    addEmoji: (target: Json, messageId: string, emoji: string) => {
      note("addEmoji", target, messageId, emoji);
      return fail("addEmoji") ?? Effect.void;
    },
    postAnswer: (target: Json, markdown: string, replace: string | null) => {
      note("postAnswer", target, markdown, replace);
      return fail("postAnswer") ?? Effect.succeed(replace ?? id("m"));
    },
    upload: (target: Json, files: Json[]) => {
      note("upload", target, files);
      return fail("upload") ?? Effect.succeed({ skipped: script.uploadSkipped ?? [], firstId: id("f") });
    },
    history: () => Effect.succeed(script.history ?? []),
    recent: () => Effect.succeed(script.recent ?? { messages: [] }),
    download: (file: Json, destination: string, maxBytes: number) => {
      note("download", file.id, destination, maxBytes);
      return fail("download") ?? Effect.void;
    },
    authorName: (user: string) => Effect.succeed(script.authorNames?.[user] ?? `Name ${user}`),
    placeName: (place: string) => Effect.succeed(script.placeNames?.[place] ?? `#${place}`),
    places: () => fail("places") ?? Effect.succeed(script.places ?? { places: [] }),
    mention: (user: string) => `<@${user}>`,
    joinPublicPlaces: () => {
      note("joinPublicPlaces");
      return Effect.void;
    },
    joinPlace: (place: string) => {
      note("joinPlace", place);
      return Effect.void;
    },
  };
  if (script.canRemove)
    adapter.remove = (target: Json, messageId: string) => {
      note("remove", target, messageId);
      return fail("remove") ?? Effect.void;
    };
  if (platform === "discord")
    adapter.postEmbeds = (target: Json, markdown: string, embeds: Json[]) => {
      note("postEmbeds", target, markdown, embeds);
      return fail("postEmbeds") ?? Effect.succeed(id("m"));
    };
  let sink: Json = null;
  let rateLimited: (retryAt: string) => void = () => undefined;
  const driver = {
    platform,
    requiredCredential: "botToken",
    createAdapter: (_credentials: Json, options: Json) => {
      rateLimited = options.rateLimited;
      return adapter;
    },
    createTransport: () => ({
      start: (value: Json) => {
        sink = value;
        note("transport.start");
      },
      reconnect: () => note("transport.reconnect"),
      stop: () => Effect.sync(() => note("transport.stop")),
    }),
  };
  const service = new MessagingService({
    threads: threads as never,
    agents: agents as never,
    credentials: credentials as never,
    drivers: [driver as never],
    downloadsRoot: root,
  });
  const overview = () =>
    platform === "slack"
      ? service.slackOverview()
      : platform === "discord"
        ? service.discordOverview()
        : service.telegramOverview();
  try {
    for (const raw of scenario.steps) {
      const step = resolveTokens(raw, tokens);
      switch (step.do) {
        case "start":
          await Effect.runPromise(service.start());
          break;
        case "state":
          sink.state(step.state);
          break;
        case "message":
          sink.message(step.message);
          break;
        case "action":
          sink.action(step.action);
          break;
        case "renamed":
          sink.renamed?.(step.name);
          break;
        case "placeCreated":
          sink.placeCreated?.(step.id);
          break;
        case "rateLimited":
          rateLimited(new Date(Date.now() + step.inSeconds * 1000).toISOString());
          break;
        case "activity":
          activityListener({ ...step.activity, link: linkById(step.activity.linkId) });
          break;
        case "approval":
          agentListener({ type: "approval", approval: step.approval });
          break;
        case "resolved":
          agentListener({ type: "agent-input-resolved", kind: "approval", requestId: step.requestId });
          break;
        case "post":
          note(
            "result",
            await Effect.runPromise(
              outbound.post("c1", step.target, step.markdown, step.files ?? [], step.embeds ?? []),
            ),
          );
          break;
        case "send":
          note("result", await Effect.runPromise(outbound[step.platform]("c1", step.send)));
          break;
        case "places":
          note("result", await Effect.runPromise(outbound.places("c1")));
          break;
        case "history":
          note("result", await Effect.runPromise(outbound.history("c1", step.placeId, step.limit, step.filter ?? {})));
          break;
        case "context":
          note("result", await Effect.runPromise(contextSource(linkById(step.linkId), step.origin)));
          break;
        case "recent":
          note(
            "result",
            await Effect.runPromise(historySource(linkById(step.linkId), step.scope, step.limit, step.filter ?? {})),
          );
          break;
        case "stop":
          await Effect.runPromise(service.stop());
          break;
        default:
          throw new Error(`unknown step ${step.do}`);
      }
      await flush();
      note("state", overview().connections[0]?.state ?? null);
    }
  } finally {
    await Effect.runPromise(service.stop());
    rmSync(root, { recursive: true, force: true });
  }
  return log;
}

// ---- scenarios ----
const IDENTITY = { workspaceId: "W1", workspaceName: "Acme", botUserId: "B1", appId: "A1", missingScopes: [] };
const TARGET = { platformChannelId: "C1", replyThreadId: "T1" };
const link = (id: string, extra: Json = {}) => ({
  linkId: id,
  connectionId: "c1",
  agentId: "a1",
  platformChannelId: "C1",
  threadKey: "T1",
  isDirect: false,
  threadId: `th-${id}`,
  title: "#C1 · hello",
  historyCursor: null,
  updatedAt: "2026-01-01T00:00:00.000Z",
  ...extra,
});
const message = (n: number, extra: Json = {}) => ({
  dedupKey: `d${n}`,
  platformChannelId: "C1",
  threadKey: "T1",
  target: TARGET,
  platformMessageId: `p${n}`,
  isDirect: false,
  requiresLink: false,
  authorId: "U1",
  text: `hello ${n}`,
  mentionedUserIds: [],
  files: [],
  ...extra,
});
const origin = (n: number, extra: Json = {}) => ({
  linkId: "L1",
  authorId: "U1",
  authorName: "Name U1",
  platformMessageId: `p${n}`,
  ...extra,
});
const started = (n: number, extra: Json = {}) => ({
  do: "activity",
  activity: {
    type: "started",
    linkId: "L1",
    turnId: `t${n}`,
    origin: origin(n),
    followUp: false,
    teammateRequest: false,
    ...extra,
  },
});
const finished = (n: number, extra: Json = {}) => ({
  do: "activity",
  activity: {
    type: "finished",
    linkId: "L1",
    turnId: `t${n}`,
    status: "completed",
    origin: origin(n),
    followUp: false,
    teammateRequest: false,
    answer: null,
    files: [],
    reason: null,
    ...extra,
  },
});
const base = (platform: string, extra: Json = {}) => ({
  platform,
  connection: {
    connectionId: "c1",
    workspaceId: "W1",
    workspaceName: "Acme",
    enabled: true,
    botUserId: null,
    appId: null,
    orchestratorAgentId: "a1",
    lastErrorCode: null,
  },
  credentials: { botToken: "secret" },
  identity: IDENTITY,
  agents: [{ id: "a1", name: "Orchestrator" }],
  links: [],
  newLinks: { L1: link("L1") },
  pings: [],
  allowedRoles: [],
  adapter: {},
  threads: {},
  ...extra,
});
const begin = [{ do: "start" }, { do: "state", state: "connected" }];
const approval = (extra: Json) => ({
  requestId: 7,
  agentId: "a1",
  threadId: "th-L1",
  turnId: "t1",
  kind: "command",
  command: "rm -rf build",
  cwd: "/repo",
  reason: null,
  grantRoot: null,
  permissions: null,
  ...extra,
});
const action = (type: string, token: string, actorId: string, extra: Json = {}) => ({
  do: "action",
  action: { type, token, actorId, target: TARGET, platformMessageId: "m1", ...extra },
});
const file = (id: string, name: string, size: number) => ({
  id,
  name,
  mimeType: "text/plain",
  size,
  url: `https://files/${id}`,
});

const scenarios: Json[] = [
  {
    name: "slack: a first message goes to the orchestrator, waits, works and answers",
    ...base("slack", { threads: { receive: [{ status: "queued", linkId: "L1", waiting: true }] } }),
    steps: [
      ...begin,
      { do: "message", message: message(1) },
      started(1),
      {
        do: "activity",
        activity: { type: "progress", linkId: "L1", turnId: "t1", origin: origin(1), text: "Reading the files" },
      },
      finished(1, { answer: "All done. <@U2>, please check." }),
    ],
  },
  {
    name: "discord: roles, workflows that start or skip, then a message",
    ...base("discord", {
      allowedRoles: [{ id: "R1", name: "Mods" }],
      threads: { mention: ["started", "skipped"], receive: [{ status: "queued", linkId: "L1", waiting: false }] },
    }),
    steps: [
      ...begin,
      { do: "message", message: message(1, { authorRoleIds: ["R2"] }) },
      { do: "message", message: message(2, { authorRoleIds: ["R1"] }) },
      { do: "message", message: message(3, { authorRoleIds: ["R1"] }) },
      { do: "message", message: message(4, { authorRoleIds: ["R1"], mentionedUserIds: ["U7"], text: "hi <@U7>" }) },
    ],
  },
  {
    name: "telegram: no agent answers yet",
    ...base("telegram", {
      connection: { ...base("telegram").connection, orchestratorAgentId: null },
      agents: [],
    }),
    steps: [...begin, { do: "message", message: message(1) }],
  },
  {
    name: "slack: stop and cancel in a conversation",
    ...base("slack", {
      links: [link("L1")],
      threads: { stop: [true, false], receive: [{ status: "queued", linkId: "L1", waiting: false }] },
    }),
    steps: [
      ...begin,
      { do: "message", message: message(1, { text: "Stop" }) },
      { do: "message", message: message(2, { text: "cancel" }) },
    ],
  },
  {
    name: "slack: too many requests wait",
    ...base("slack", { links: [link("L1")], threads: { receive: [{ status: "busy", linkId: "L1" }] } }),
    steps: [...begin, { do: "message", message: message(1) }],
  },
  {
    name: "slack: the same message twice is handed over once",
    ...base("slack", { links: [link("L1")], threads: { receive: [{ status: "duplicate" }] } }),
    steps: [...begin, { do: "message", message: message(1) }, { do: "message", message: message(1) }],
  },
  {
    name: "approval: others are refused, the requester approves, a second click is late",
    ...base("slack", { links: [link("L1")], threads: { runningOrigin: { L1: origin(1) } } }),
    steps: [
      ...begin,
      { do: "approval", approval: approval({}) },
      action("approval", "<token1>", "U2", { decision: "accept" }),
      action("approval", "<token1>", "U1", { decision: "accept" }),
      action("approval", "<token2>", "U1", { decision: "decline" }),
    ],
  },
  {
    name: "approval: a teammate asks, the host answers, a request without requester",
    ...base("slack", {
      links: [link("L1")],
      agents: [
        { id: "a1", name: "Orchestrator" },
        { id: "a2", name: "Helper" },
      ],
      threads: { teammateRequest: { "a2:t2": { linkId: "L1", origin: origin(1) } } },
    }),
    steps: [
      ...begin,
      {
        do: "approval",
        approval: approval({
          requestId: "r2",
          agentId: "a2",
          threadId: "th-x",
          turnId: "t2",
          kind: "file-change",
          command: null,
          cwd: null,
          reason: "update the docs",
        }),
      },
      { do: "resolved", requestId: "r2" },
      { do: "approval", approval: approval({ requestId: 9, kind: "permissions", command: "", cwd: "/repo" }) },
      action("approval", "<token3>", "U1", { decision: "accept" }),
      { do: "resolved", requestId: 9 },
    ],
  },
  {
    name: "approval: the agent is gone when the requester approves",
    ...base("discord", { links: [link("L1")], threads: { runningOrigin: { L1: origin(1) }, respondFails: true } }),
    steps: [
      ...begin,
      { do: "approval", approval: approval({}) },
      action("approval", "<token2>", "U1", { decision: "decline" }),
    ],
  },
  {
    name: "stop button: only the requester stops, a cancel ends the post",
    ...base("slack", { links: [link("L1")] }),
    steps: [
      ...begin,
      started(1),
      action("stop", "<token1>", "U2"),
      action("stop", "<token1>", "U1"),
      { do: "activity", activity: { type: "cancelled", linkId: "L1", origin: origin(1) } },
    ],
  },
  {
    name: "turn ends: failed, no answer, teammate report, quiet answer",
    ...base("slack", { links: [link("L1")], adapter: { canRemove: true } }),
    steps: [
      ...begin,
      started(1),
      finished(1, { status: "failed", reason: "The provider refused." }),
      started(2),
      finished(2),
      started(3, { teammateRequest: true }),
      finished(3, { teammateRequest: true, answer: "**Status:** done. Files changed." }),
      started(4),
      finished(4, { answer: "NO_REPLY" }),
      started(5, { followUp: true }),
      finished(5, { followUp: true, status: "interrupted" }),
    ],
  },
  {
    name: "turn ends: answer files are sent and a skipped one is named",
    ...base("telegram", { links: [link("L1")], adapter: { uploadSkipped: ["b.txt"] } }),
    steps: [
      ...begin,
      started(1),
      finished(1, {
        answer: "Here they are.",
        files: [
          { name: "a.txt", path: "/out/a.txt", mimeType: "text/plain" },
          { name: "b.txt", path: "/out/b.txt", mimeType: "text/plain" },
        ],
      }),
      finished(2, {
        origin: origin(2),
        answer: null,
        files: [{ name: "c.txt", path: "/out/c.txt", mimeType: "text/plain" }],
      }),
    ],
  },
  {
    name: "turn ends: the answer post fails and the failure text waits for a retry",
    ...base("slack", {
      links: [link("L1")],
      adapter: { fail: { postAnswer: [{ kind: "slack", code: "msg_too_long" }] } },
    }),
    steps: [...begin, started(1), finished(1, { answer: "A long answer" })],
  },
  {
    name: "slack outbound: posts, refusals, files, places, history, sends",
    ...base("slack", {
      adapter: {
        places: { places: [{ id: "C1", name: "general", kind: "channel" }] },
        recent: { messages: [{ id: "p9", authorName: "Ann", text: "old", sentAt: "2026-01-01T00:00:00.000Z" }] },
        fail: { postAnswer: [null, { kind: "slack", method: "chat.postMessage", code: "channel_not_found" }] },
      },
    }),
    steps: [
      ...begin,
      { do: "post", target: { platformChannelId: "C2", replyThreadId: null }, markdown: "Hi <@U2> and <@B1>" },
      { do: "post", target: { platformChannelId: "C2", replyThreadId: null }, markdown: "x", embeds: [{ title: "t" }] },
      { do: "post", target: { platformChannelId: "C2", replyThreadId: null }, markdown: "Again" },
      {
        do: "post",
        target: { platformChannelId: "C2", replyThreadId: null },
        markdown: "  ",
        files: [{ name: "a.txt", path: "/out/a.txt", mimeType: "text/plain" }],
      },
      { do: "places" },
      { do: "history", placeId: "C1", limit: 5 },
      { do: "history", placeId: "C1", limit: 5, filter: { query: "old" } },
      { do: "history", placeId: "C9", limit: 5 },
      { do: "send", platform: "slack", send: { action: "reply", channelId: "C1", threadId: "T1", text: "ok" } },
      { do: "send", platform: "slack", send: { action: "react", channelId: "C1", messageId: "p1", emoji: "eyes" } },
      { do: "send", platform: "discord", send: { action: "post", channelId: "C1", text: "wrong platform" } },
    ],
  },
  {
    name: "discord outbound: embeds, links, replies, files",
    ...base("discord", { adapter: { uploadSkipped: ["b.txt"] } }),
    steps: [
      ...begin,
      {
        do: "post",
        target: { platformChannelId: "C1", replyThreadId: null },
        markdown: "Report",
        embeds: [
          { title: "Build", description: "green", fields: [{ name: "time", value: "3 min" }], footer: { text: "ci" } },
        ],
      },
      { do: "send", platform: "discord", send: { action: "reply", channelId: "C1", messageId: "p1", text: "Thanks" } },
      {
        do: "post",
        target: { platformChannelId: "C1", replyThreadId: null },
        markdown: "Two files",
        files: [
          { name: "a.txt", path: "/out/a.txt", mimeType: "text/plain" },
          { name: "b.txt", path: "/out/b.txt", mimeType: "text/plain" },
        ],
      },
    ],
  },
  {
    name: "telegram outbound and a renamed chat",
    ...base("telegram", {
      identity: { ...IDENTITY, workspaceId: "-100" },
      credentials: { botToken: "secret", chatTitle: "Old" },
    }),
    steps: [
      ...begin,
      { do: "post", target: { platformChannelId: "-200", replyThreadId: null }, markdown: "Hi" },
      { do: "send", platform: "telegram", send: { action: "post", text: "Hello chat" } },
      { do: "send", platform: "telegram", send: { action: "reply", threadKey: "T1", messageId: "5", text: "Re" } },
      { do: "send", platform: "telegram", send: { action: "react", messageId: "5", emoji: "👍" } },
      { do: "renamed", name: "New name" },
      { do: "placeCreated", id: "C5" },
    ],
  },
  {
    name: "identify: the platform refuses the token",
    ...base("slack", { identityFail: { kind: "connection", state: "invalid_token" } }),
    steps: [{ do: "start" }],
  },
  {
    name: "identify: the platform cannot be reached",
    ...base("discord", { identityFail: { kind: "other", message: "offline" } }),
    steps: [{ do: "start" }],
  },
  {
    name: "a bot removed from its chat",
    ...base("telegram"),
    steps: [...begin, { do: "state", state: "removed" }],
  },
  {
    name: "files: downloads, limits, quotes and earlier files",
    ...base("discord", {
      links: [link("L1")],
      threads: {
        receive: [
          { status: "queued", linkId: "L1", waiting: false },
          { status: "queued", linkId: "L1", waiting: false },
          { status: "queued", linkId: "L1", waiting: false },
          { status: "queued", linkId: "L1", waiting: false },
        ],
        received: ["messaging:c1:C1:p11"],
      },
      adapter: {
        fail: {
          download: [null, null, { kind: "other", message: "file_too_large" }, { kind: "other", message: "reset" }],
        },
        history: [
          {
            id: "p10",
            authorName: "Bo",
            text: "first",
            sentAt: "2026-01-01T00:00:00.000Z",
            files: [file("F5", "early.txt", 3)],
          },
          {
            id: "p11",
            authorName: "Cy",
            text: "second",
            sentAt: "2026-01-01T00:00:01.000Z",
            files: [file("F6", "given.txt", 3)],
          },
          {
            id: "p12",
            authorName: "Di",
            text: "third",
            sentAt: "2026-01-01T00:00:02.000Z",
            files: [file("F7", "late.txt", 3)],
          },
        ],
      },
    }),
    steps: [
      ...begin,
      {
        do: "message",
        message: message(1, { files: [file("F1", "notes.txt", 10), file("F2", "big.zip", 200 * 1024 * 1024)] }),
      },
      {
        do: "message",
        message: message(2, {
          replyTo: {
            authorName: "Ann",
            text: "see <@U9>",
            mentionedUserIds: ["U9"],
            sentAt: "2026-01-01T00:00:00.000Z",
            messageId: "p0",
            files: [file("F3", "q.txt", 5)],
          },
        }),
      },
      { do: "message", message: message(3, { files: [file("F4", "../x.bin", 7), file("F8", "y.bin", 7)] }) },
      { do: "message", message: message(4) },
    ],
  },
  {
    name: "slack pings: a reply to a post of the orchestrator, and a ping that is not for this person",
    ...base("slack", {
      pings: [
        {
          connectionId: "c1",
          platformChannelId: "C1",
          threadKey: "T1",
          userId: "U1",
          agentId: "a1",
          text: "Can you check?",
          createdAt: "2026-01-01T00:00:00.000Z",
        },
      ],
      threads: { receive: [{ status: "queued", linkId: "L1", waiting: false }] },
    }),
    steps: [
      ...begin,
      { do: "message", message: message(1, { requiresLink: true, authorId: "U3" }) },
      { do: "message", message: message(2, { requiresLink: true }) },
    ],
  },
  {
    name: "rate limit, context and recent messages",
    ...base("slack", {
      links: [link("L1", { historyCursor: "p0" })],
      adapter: {
        history: [{ id: "p2", authorName: "Ann", text: "earlier", sentAt: "2026-01-01T00:00:00.000Z" }],
        recent: {
          messages: [{ id: "p2", authorName: "Ann", text: "earlier", sentAt: "2026-01-01T00:00:00.000Z" }],
          note: "Only the newest.",
        },
      },
    }),
    steps: [
      ...begin,
      { do: "rateLimited", inSeconds: 3600 },
      { do: "state", state: "connected" },
      { do: "context", linkId: "L1", origin: origin(3) },
      { do: "recent", linkId: "L1", scope: "conversation", limit: 10 },
      { do: "recent", linkId: "L1", scope: "channel", limit: 10, filter: { query: "earl" } },
      { do: "stop" },
      { do: "context", linkId: "L1", origin: origin(3) },
      { do: "recent", linkId: "L1", scope: "channel", limit: 10 },
    ],
  },
  {
    name: "a status post the platform replaced while the agent works",
    ...base("discord", { links: [link("L1")], adapter: { editIds: { m1: "m9" }, canRemove: true } }),
    steps: [
      ...begin,
      started(1),
      {
        do: "activity",
        activity: { type: "progress", linkId: "L1", turnId: "t1", origin: origin(1), text: "x".repeat(1200) },
      },
      finished(1, { answer: "Done" }),
    ],
  },
];

const results: Json[] = [];
for (const scenario of scenarios) results.push({ scenario, log: await run(scenario) });

const texts = [
  ["status.messaging.working"],
  ["status.messaging.queued"],
  ["status.messaging.busy"],
  ["status.messaging.failed"],
  ["status.messaging.noAnswer"],
  ["status.messaging.stopped"],
  ["status.messaging.stop"],
  ["status.messaging.noAgent"],
  ["status.messaging.discordNoAgent"],
  ["status.messaging.telegramNoAgent"],
  ["status.messaging.whatsappNoAgent"],
  ["status.messaging.approvalTitle"],
  ["status.messaging.approvalTitleTeammate", { agent: "Ada" }],
  ["status.messaging.approvalCommand"],
  ["status.messaging.approvalFileChange"],
  ["status.messaging.approvalPermissions"],
  ["status.messaging.approve"],
  ["status.messaging.deny"],
  ["status.messaging.approvedBy", { user: "@U1" }],
  ["status.messaging.deniedBy", { user: "@U1" }],
  ["status.messaging.answeredOnHost"],
  ["status.messaging.requestInactive"],
  ["status.messaging.onlyRequester", { user: "@U1" }],
  ["status.messaging.hostOnly"],
  ["status.messaging.filesSkipped", { names: "a.txt, b.txt" }],
  ["status.messaging.whatsappNotDelivered"],
  ["status.messaging.whatsappPartlyDelivered"],
].map(([key, values]) => ({ key, text: sourceText(key as never, values as never) }));

writeFileSync(join(out, "service-loop.json"), `${JSON.stringify({ scenarios: results, texts }, null, 1)}\n`);
console.log(`loop scenarios ${results.length}, log entries ${results.reduce((n, r) => n + r.log.length, 0)}`);
