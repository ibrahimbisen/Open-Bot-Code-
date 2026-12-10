// biome-ignore-all lint: fixture recorder, run by hand with bun.
// Records the answers of the real Electron code of the group `servers` (`ipc/team-handlers.ts` over
// `RemoteServerManager`) against a fake host on 127.0.0.1, for the Rust replay in
// `crates/servers/tests/servers_parity.rs`. Run from the repository root:
//
//   TZ=UTC ~/Developer/heavy-lock.sh ~/.bun/bin/bun --preload ./crates/servers/tests/ts/srv1b-electron-stub.ts \
//     crates/servers/tests/ts/record-srv1.ts
//
// Writes `crates/servers/tests/fixtures/servers.json`. Uses only a temporary folder. Each step records the IPC
// outcome, the requests that reached the fake host (method, path, body, the CodeBot and authorization headers), the
// `changed` events of the manager and the calls of the fake local host. The fake host's address is written `{api}`.
import { createPrivateKey, createPublicKey, sign } from "node:crypto";
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { Effect } from "effect";
import { createInviteUrl } from "../../../../packages/contracts/src/invite-links";
import { IPC_ENDPOINTS } from "../../../../packages/contracts/src/ipc";
import { teamIpcHandlers } from "../../../../src/main/ipc/team-handlers";
import { RemoteServerManager } from "../../../../src/main/remote-server-manager";
import { fingerprint } from "../../../../src/main/team-store";

if (process.env.TZ !== "UTC") throw new Error("Run with TZ=UTC.");
const handlers = (globalThis as any).__srv1bHandlers as Map<string, (event: unknown, payload: unknown) => unknown>;
const fixtures = resolve(import.meta.dir, "../fixtures");
const EVENT = { senderFrame: { url: "codebot-app://app/index.html" } };

const SEED_HEX = "9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60";
const PKCS8_PREFIX = Buffer.from("302e020100300506032b657004220420", "hex");
const PRIVATE_KEY = createPrivateKey({
  key: Buffer.concat([PKCS8_PREFIX, Buffer.from(SEED_HEX, "hex")]),
  format: "der",
  type: "pkcs8",
});
const PUBLIC_KEY_PEM = createPublicKey(PRIVATE_KEY).export({ type: "spki", format: "pem" }).toString();
const FINGERPRINT = fingerprint(PUBLIC_KEY_PEM);
const SERVER_ID = "5f0c6a52-1a2b-4c3d-8e9f-0a1b2c3d4e5f";
const INVITE_TOKEN = "invite-token-0123456789abcdef";
const SESSION_TOKEN = "session-token-0123456789";

const MEMBER = {
  id: "m-2",
  username: "max",
  email: "max@example.com",
  name: "Max",
  avatarUrl: null,
  role: "member",
  createdAt: "2026-01-01T00:00:00.000Z",
  disabled: false,
};
const OWNER = {
  id: "m-1",
  username: "olive",
  email: null,
  name: "Olive",
  avatarUrl: null,
  role: "owner",
  createdAt: "2026-01-01T00:00:00.000Z",
  disabled: false,
};
const MESSAGE = {
  id: "d-1",
  threadId: "t-1",
  senderMemberId: "m-1",
  recipientMemberId: "m-2",
  text: "hi",
  createdAt: "2026-01-02T00:00:00.000Z",
  sequence: 1,
};
const PRESENCE = {
  serverId: SERVER_ID,
  members: [{ memberId: "m-1", username: "olive", name: "Olive", online: true, typingAgentId: null }],
  updatedAt: "2026-01-03T00:00:00.000Z",
};

// The answers of the fake host: "METHOD path" (with the query) -> { status, body }. `/v1/identity` signs the challenge.
const ROUTES: Record<string, { status: number; body: unknown }> = {
  "GET /v1/compatibility": {
    status: 200,
    body: {
      appVersion: "9.9.9",
      protocol: { minimum: 1, maximum: 7 },
      capabilities: ["member-leave-v1", "agent-notification-levels-v1"],
    },
  },
  "POST /v1/invitations/preview": {
    status: 200,
    body: { role: "member", expiresAt: "2026-02-01T00:00:00.000Z", emailBound: false },
  },
  "POST /v1/join/account": { status: 200, body: { member: { role: "member" }, sessionToken: SESSION_TOKEN } },
  "POST /v1/auth/account": { status: 200, body: { member: { role: "admin" }, sessionToken: `${SESSION_TOKEN}-2` } },
  "GET /v1/team/members": { status: 200, body: [OWNER, MEMBER] },
  "PATCH /v1/team/members/m-2": { status: 200, body: { ...MEMBER, role: "admin" } },
  "DELETE /v1/team/members/m-2": { status: 204, body: null },
  "GET /v1/team/invites": {
    status: 200,
    body: [
      { id: "i-1", role: "member", expiresAt: "2026-02-01T00:00:00.000Z", usedAt: null, email: null, useCount: 2 },
    ],
  },
  "POST /v1/team/invites": {
    status: 200,
    body: {
      id: "i-2",
      role: "admin",
      expiresAt: "2026-02-01T00:00:00.000Z",
      usedAt: null,
      email: "new@example.com",
      inviteUrl: "https://example.com/invite",
    },
  },
  "DELETE /v1/team/invites/i-1": { status: 204, body: null },
  "GET /v1/team/presence": { status: 200, body: PRESENCE },
  "GET /v1/direct/threads": {
    status: 200,
    body: [
      {
        threadId: "t-1",
        otherMemberId: "m-1",
        lastMessage: MESSAGE,
        unreadCount: 1,
        updatedAt: "2026-01-02T00:00:00.000Z",
      },
    ],
  },
  "GET /v1/direct/conversations/m-1": {
    status: 200,
    body: { threadId: "t-1", otherMemberId: "m-1", messages: [MESSAGE], revision: 3 },
  },
  "GET /v1/direct/conversations/m-1/page?anchor=latest&limit=20": {
    status: 200,
    body: {
      threadId: "t-1",
      otherMemberId: "m-1",
      messages: [MESSAGE],
      revision: 3,
      pageInfo: { hasOlder: false, olderCursor: null },
    },
  },
  "POST /v1/direct/messages": { status: 200, body: { ...MESSAGE, id: "d-2", text: "hello", sequence: 2 } },
  "POST /v1/direct/conversations/m-1/read": {
    status: 200,
    body: { unreadCount: 0, firstUnreadMessageId: null, throughSequence: 2 },
  },
  "POST /v1/agent-notification-levels/server": { status: 200, body: { server: "needs-me", agents: [] } },
  "POST /v1/team/leave": { status: 204, body: null },
};

const requests: unknown[] = [];
let overrides: Record<string, { status: number; body: unknown }> = {};

const host = Bun.serve({
  hostname: "127.0.0.1",
  port: 0,
  async fetch(request) {
    const url = new URL(request.url);
    const text = await request.text();
    const headers: Record<string, string> = {};
    for (const [name, value] of request.headers) {
      const key = name.toLowerCase();
      if (key === "authorization" || key === "content-type" || key.startsWith("codebot-")) headers[key] = value;
    }
    const query = url.pathname === "/v1/identity" ? "?challenge={challenge}" : url.search;
    requests.push({
      method: request.method,
      path: `${url.pathname}${query}`,
      body: text ? JSON.parse(text) : null,
      headers: sorted(headers),
    });
    if (url.pathname === "/v1/identity") {
      const challenge = url.searchParams.get("challenge") ?? "";
      return Response.json({
        serverId: SERVER_ID,
        publicKey: PUBLIC_KEY_PEM,
        serverName: "Fake Host",
        fingerprint: FINGERPRINT,
        challenge,
        signature: sign(null, Buffer.from(challenge), PRIVATE_KEY).toString("base64url"),
        logoVersion: null,
      });
    }
    const key = `${request.method} ${url.pathname}${url.search}`;
    const route = overrides[key] ?? ROUTES[key];
    if (!route) return Response.json({ error: "Not found.", code: "not_found" }, { status: 404 });
    if (route.status === 204) return new Response(null, { status: 204 });
    return Response.json(route.body, { status: route.status });
  },
});
const API = `http://127.0.0.1:${host.port}`;

function sorted(record: Record<string, string>): Record<string, string> {
  return Object.fromEntries(Object.entries(record).sort(([left], [right]) => (left < right ? -1 : 1)));
}

function wire(value: unknown): unknown {
  if (value === undefined) return null;
  return JSON.parse(JSON.stringify(value).replaceAll(API, "{api}"));
}

function errorOf(error: unknown) {
  const name = error instanceof Error ? error.name : "";
  const carried = /^Error\[ref:(.*)\]$/u.exec(name)?.[1] ?? null;
  return { message: error instanceof Error ? error.message : String(error), reference: carried };
}

async function invoke(channel: string, payload: unknown) {
  const listener = handlers.get(channel);
  if (!listener) throw new Error(`no handler for ${channel}`);
  try {
    return { result: wire(await listener(EVENT, payload)) };
  } catch (error) {
    return { error: errorOf(error) };
  }
}

const settle = () => new Promise((done) => setTimeout(done, 30));

const HOST_STATUS = {
  configured: true,
  phase: "running",
  serverName: "My Mac",
  logoUrl: null,
  appearance: null,
  apiUrl: "http://127.0.0.1:4100",
  remoteDesktopReady: false,
};

type Step = Record<string, unknown>;

function world() {
  const scratch = mkdtempSync(join(tmpdir(), "srv1-record-"));
  const hostCalls: unknown[] = [];
  const events: unknown[] = [];
  const cipher = {
    encrypt: (value: string) => Buffer.from(`sealed:${value}`),
    decrypt: (value: Buffer) => value.toString().replace(/^sealed:/u, ""),
  };
  const account = {
    createTeamAuthTicket: (serverId: string) => Effect.succeed(`ticket-${serverId}`),
    getEmail: () => " Olive@Example.COM ",
  };
  const manager = new RemoteServerManager(
    join(scratch, "codebot-remote-servers-v1.json"),
    cipher as any,
    account as any,
    {
      allowLocalDevelopmentInvites: true,
      appVersion: "1.2.3",
    },
  );
  manager.on("changed", (servers) => events.push(wire(servers)));
  const fakeHost = {
    getStatus: () => HOST_STATUS,
    getPresence: () => {
      hostCalls.push({ op: "getPresence" });
      return { serverId: "local", members: [], updatedAt: "2026-01-04T00:00:00.000Z" };
    },
    setTyping: (input: unknown) => {
      hostCalls.push({ op: "setTyping", input });
    },
    listDirectThreads: () => {
      hostCalls.push({ op: "listDirectThreads" });
      return [];
    },
    readDirectConversation: (memberId: string) => {
      hostCalls.push({ op: "readDirectConversation", memberId });
      return { local: true };
    },
    readDirectConversationPage: (memberId: string, anchor: unknown, limit: number) => {
      hostCalls.push({ op: "readDirectConversationPage", memberId, anchor, limit });
      return { local: true };
    },
    sendDirectMessage: (input: unknown) => {
      hostCalls.push({ op: "sendDirectMessage", input });
      return { local: true };
    },
    markDirectRead: (input: unknown) => {
      hostCalls.push({ op: "markDirectRead", input });
      return { local: true };
    },
    setDirectTyping: (input: unknown) => {
      hostCalls.push({ op: "setDirectTyping", input });
    },
  };
  const ownerTransfers = {
    pendingOwnerTransfer: (hostId: string) => Effect.succeed({ hostId, pending: null }),
    startOwnerTransfer: (hostId: string, email: string) => Effect.succeed({ hostId, email }),
    cancelOwnerTransfer: (hostId: string) => Effect.succeed(undefined),
  };
  handlers.clear();
  const group = teamIpcHandlers({
    host: fakeHost as any,
    localServers: null,
    ownerTransfers: ownerTransfers as any,
    remoteDesktop: {} as any,
    remoteServers: manager,
    takePendingInvite: () => null,
  }).servers;
  for (const [name, bound] of Object.entries(group))
    (bound as (channel: string) => void)((IPC_ENDPOINTS.servers as any)[name].channel);
  return { scratch, hostCalls, events, manager };
}

async function run(name: string, steps: Step[]) {
  const current = world();
  await Effect.runPromise(current.manager.initialize());
  const file = join(current.scratch, "codebot-remote-servers-v1.json");
  const out: Step[] = [];
  for (const step of steps) {
    requests.length = 0;
    current.hostCalls.length = 0;
    current.events.length = 0;
    overrides = (step.host as typeof overrides | undefined) ?? {};
    const payload = JSON.parse(JSON.stringify(step.payload).replaceAll("{invite}", INVITE));
    const outcome = await invoke(step.channel as string, payload);
    await settle();
    out.push({
      ...step,
      outcome,
      requests: wire(requests),
      events: wire(current.events),
      hostCalls: wire(current.hostCalls),
      file: existsSync(file) ? wire(JSON.parse(readFileSync(file, "utf8"))) : null,
    });
  }
  await Effect.runPromise(current.manager.stop());
  rmSync(current.scratch, { recursive: true, force: true });
  return { name, steps: out };
}

const s = (channel: string, payload?: unknown, host?: Record<string, { status: number; body: unknown }>) => ({
  channel: `servers:${channel}`,
  payload: payload ?? null,
  ...(host ? { host } : {}),
});
const scoped = (serverId: string, payload?: unknown) => ({ serverId, payload: payload ?? null });
const INVITE = createInviteUrl(
  { apiUrl: `${API}/`, serverId: SERVER_ID, fingerprint: FINGERPRINT, token: INVITE_TOKEN },
  { allowLocalDevelopmentApiUrl: true },
);

const scenarios = [
  await run("inputs", [
    s("list"),
    s("select", {}),
    s("select", "unknown-server"),
    s("reorder", { serverIds: "x" }),
    s("reorder", { serverIds: ["a"] }),
    s("set-muted", { serverId: "local", muted: "yes" }),
    s("set-muted", { serverId: "local", muted: true, durationMs: 5 }),
    s("set-hidden", { serverId: "local", hidden: true }),
    s("set-notification-level", { serverId: "local", level: "loud" }),
    s("join", {}),
    s("join", { inviteUrl: "https://example.com/not-an-invite" }),
    s("login", { serverId: "missing" }),
    s("remove", "local"),
    s("update-member", scoped(SERVER_ID, { memberId: "m-2", role: "boss" })),
    s("create-invite", scoped(SERVER_ID, { role: "owner" })),
    s("set-typing", { agentId: null, typing: true }),
    s("mark-direct-read", { memberId: "m-1", throughSequence: "2" }),
    s("get-owner-transfer", scoped("local")),
    s("start-owner-transfer", scoped("local", "a@example.com")),
  ]),
  await run("local", [
    s("set-muted", { serverId: "local", muted: true, durationMs: null }),
    s("set-notification-level", { serverId: "local", level: "nothing" }),
    s("get-presence"),
    s("get-presence-for", "local"),
    s("set-typing", { agentId: "a-1", typing: true }),
    s("list-direct-threads"),
    s("read-direct-conversation", "m-1"),
    s("read-direct-conversation-page", { memberId: "m-1", limit: 20 }),
    s("send-direct-message", { memberId: "m-1", text: "hello" }),
    s("mark-direct-read", { memberId: "m-1", throughSequence: 2 }),
    s("set-direct-typing", { memberId: "m-1", typing: false }),
    s("set-muted", { serverId: "local", muted: false }),
  ]),
  await run("joined", [
    s("preview-invite", { inviteUrl: "{invite}" }),
    s("join", { inviteUrl: "{invite}" }),
    s("list"),
    s("list-members", SERVER_ID),
    s("update-member", scoped(SERVER_ID, { memberId: "m-2", role: "admin" })),
    s("remove-member", scoped(SERVER_ID, "m-2")),
    s("list-invites", SERVER_ID),
    s("create-invite", scoped(SERVER_ID, { role: "admin", email: "new@example.com" })),
    s("create-invite", scoped(SERVER_ID, { role: "member", permanent: true })),
    s("revoke-invite", scoped(SERVER_ID, "i-1")),
    s("get-presence-for", SERVER_ID),
    s("get-owner-transfer", scoped(SERVER_ID)),
    s("set-notification-level", { serverId: SERVER_ID, level: "needs-me" }),
    s("set-muted", { serverId: SERVER_ID, muted: true }),
    s("list-direct-threads"),
    s("read-direct-conversation", "m-1"),
    s("read-direct-conversation-page", { memberId: "m-1", limit: 20 }),
    s("send-direct-message", { memberId: "m-1", text: "hello" }),
    s("mark-direct-read", { memberId: "m-1", throughSequence: 2 }),
    s("set-typing", { agentId: "a-1", typing: true }),
    s("refresh-identity", SERVER_ID),
    s("retry-connection", SERVER_ID),
    s("select", "local"),
    s("reorder", { serverIds: [SERVER_ID] }),
    s("login", { serverId: SERVER_ID }),
    s("list-members", SERVER_ID, {
      "GET /v1/team/members": { status: 401, body: { error: "Sign in again.", code: "unauthorized" } },
    }),
    s("list"),
    s(
      "login",
      { serverId: SERVER_ID },
      { "POST /v1/auth/account": { status: 403, body: { error: "No access.", code: "forbidden" } } },
    ),
    s("remove", SERVER_ID),
    s("list"),
  ]),
];

host.stop(true);
writeFileSync(
  join(fixtures, "servers.json"),
  `${JSON.stringify({ seedHex: SEED_HEX, publicKeyPem: PUBLIC_KEY_PEM, serverId: SERVER_ID, inviteToken: INVITE_TOKEN, routes: ROUTES, hostStatus: HOST_STATUS, scenarios }, null, 2)}\n`,
);
console.log("wrote servers.json");
process.exit(0);
