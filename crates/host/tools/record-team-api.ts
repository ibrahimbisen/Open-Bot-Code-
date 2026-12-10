// biome-ignore-all lint: fixture recorder, run by hand with bun.
// Records the TypeScript Team API server (`src/main/team-api-server.ts`, a real `TeamApiServer` on a loopback port with
// a real `TeamStore`) answering one list of HTTP requests, as `scripts/team-api-routes-e2e.ts` drives it. Writes
// `tests/fixtures/team-api.json` (the requests, the answers, and the team file the server used);
// `tests/api_server.rs` (`the_answers_match_the_typescript_recording`) replays it against the Rust server on the
// same team file. Run:
//   $OBC/tools/heavy.sh ~/.bun/bin/bun crates/host/tools/record-team-api.ts
// Placeholders in requests: `<token>` and `<owner>` (the owner's session and id, from "sign in"), `<memberToken>` and
// `<member>` (from "join"), `<invite>` (the invitation made before the recording). In answers: the same, plus UUIDs
// (`<uuid>`), ISO times (`<time>`) and direct thread ids (`<thread>`).

import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { request as httpRequest } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { plugin } from "bun";

const APP_VERSION = "1.2.3";
const OWNER = { username: "owner", password: "correct horse battery" };

plugin({
  name: "team-api-electron-boundary",
  setup(build) {
    class Inert {}
    build.module("electron", () => ({
      loader: "object",
      exports: {
        app: { getPath: () => tmpdir(), getVersion: () => APP_VERSION, isPackaged: false, on: () => undefined },
        BrowserWindow: Object.assign(class extends Inert {}, { getAllWindows: () => [] }),
        MessageChannelMain: class extends Inert {},
        Notification: Object.assign(class extends Inert {}, { isSupported: () => false }),
        clipboard: {},
        dialog: {},
        ipcMain: { handle: () => undefined, removeHandler: () => undefined, on: () => undefined },
        nativeImage: {},
        net: {},
        powerMonitor: { on: () => undefined },
        safeStorage: { isEncryptionAvailable: () => false },
        screen: {},
        session: {},
        shell: { openExternal: async () => undefined },
        systemPreferences: {},
        webContents: { getAllWebContents: () => [] },
      },
    }));
  },
});

const { Effect } = await import("effect");
const { AgentService } = await import("../../../src/backend/agent-service");
const { AgentStore } = await import("../../../src/backend/agent-store");
const { CodeBotDatabase } = await import("../../../src/backend/codebot-database");
const { runCauseEffect } = await import("../../../src/backend/effect-boundary");
const { MailboxStore } = await import("../../../src/backend/mailbox-store");
const { SidebarLayoutStore } = await import("../../../src/backend/sidebar-layout-store");
const { TeamApiServer } = await import("../../../src/main/team-api-server");
const { TeamStore } = await import("../../../src/main/team-store");
const { TeamChatStore } = await import("../../../src/backend/team-chat-store");
const { RemoteWorkflowError } = await import("../../../src/main/remote-service-effects");

const unused = () => Effect.die(new Error("Not used by this recording."));
const agentBrowser = new Proxy(
  {},
  {
    get: (_target, key) =>
      key === "listTabs"
        ? () => []
        : key === "toolCanUseTab"
          ? () => false
          : key === "userControlTabFor" || key === "agentTab"
            ? () => null
            : key === "onChanged" || key === "onControlChanged" || key === "onDocumentChanged"
              ? () => () => {}
              : key === "close" || key === "clearAgentSession"
                ? () => Effect.void
                : key === "then"
                  ? undefined
                  : () => undefined,
  },
);
const teamBrowser = new Proxy(
  {},
  {
    get: (_target, key) =>
      key === "listTabs"
        ? () => []
        : key === "getControlState"
          ? () => ({ sessions: [] })
          : key === "getDisplayState"
            ? () => ({ tabs: [], activeTabId: null })
            : key === "isPrivate"
              ? () => false
              : key === "then"
                ? undefined
                : key === "releaseUserControlHeldBy" ||
                    key === "releaseUserControl" ||
                    key === "releaseUserControlRefused"
                  ? () => {}
                  : unused,
  },
);

const root = mkdtempSync(join(tmpdir(), "record-team-api-"));
const userData = join(root, "user-data");
const database = new CodeBotDatabase(userData);
const agentStore = new AgentStore(userData, join(root, "home"), database);
const mailbox = new MailboxStore(userData, agentStore.sharedRoot, agentStore.database);
const sidebar = new SidebarLayoutStore(join(userData, "sidebar-layout.json"));
const teamFile = join(userData, "codebot-team-server-v2.json");
const team = new TeamStore(teamFile);
await runCauseEffect(sidebar.initialize());
await runCauseEffect(agentStore.initialize());
await runCauseEffect(mailbox.initialize());
await runCauseEffect(team.initialize());
await runCauseEffect(team.configure("Test Server", OWNER.username, OWNER.password));
const invite = await runCauseEffect(team.createInvite("member"));
const emailInvite = await runCauseEffect(team.createInvite("admin", "invited@example.test"));
const accountInvite = await runCauseEffect(team.createInvite("member"));
// `redeemCentralTicket`: the accounts of the tickets the requests carry (the same table is in `tests/api_server.rs`).
const ACCOUNTS: Record<string, unknown> = {
  "ticket-new": {
    id: "acct-new",
    email: "New.Person@Example.test",
    name: "New Person",
    avatarUrl: null,
    chatColor: "#1a2b3c",
  },
  "ticket-invited": { id: "acct-invited", email: "invited@example.test", name: null, avatarUrl: null },
};
const redeemCentralTicket = (ticket: string, _serverId: string) =>
  ticket === "ticket-fail"
    ? Effect.fail(new RemoteWorkflowError({ cause: new Error("The account service is unreachable.") }))
    : Effect.succeed((ACCOUNTS[ticket] ?? null) as never);
const chatDatabase = new CodeBotDatabase(join(root, "chat-data"));
await runCauseEffect(chatDatabase.initialize());
const teamFileText = readFileSync(teamFile, "utf8");
const agents = new AgentService({
  store: agentStore,
  mailbox,
  browser: agentBrowser as never,
  sidebarLayout: sidebar,
});
const server = new TeamApiServer({
  store: team,
  agents,
  mailbox,
  browser: teamBrowser as never,
  sidebarLayout: sidebar,
  appVersion: APP_VERSION,
  // A database of its own: the Rust replay starts from an empty app database (the agent store above already wrote
  // events, which move the sequence numbers of the direct messages).
  chat: new TeamChatStore(chatDatabase),
  redeemCentralTicket,
});
const port = await Effect.runPromise(server.start());

interface Entry {
  name: string;
  method: string;
  target: string;
  headers: Record<string, string>;
  body?: string;
  /** A body of this many spaces (too large for JSON_LIMIT). */
  bodySize?: number;
  upgrade?: boolean;
}

const V9 = { "CodeBot-Protocol-Version": "9", "CodeBot-App-Version": APP_VERSION };
const BEARER = "Bearer <token>";
const UPGRADE = {
  Upgrade: "websocket",
  Connection: "Upgrade",
  "Sec-WebSocket-Version": "13",
  "Sec-WebSocket-Key": "dGhlIHNhbXBsZSBub25jZQ==",
};
const login = JSON.stringify({ username: OWNER.username, password: OWNER.password });
const OWNER_AUTH = { ...V9, Authorization: BEARER };
const MEMBER_AUTH = { ...V9, Authorization: "Bearer <memberToken>" };
const send_ = (memberId: string, text: string, clientMessageId: string) =>
  JSON.stringify({ memberId, text, clientMessageId });
const entries: Entry[] = [
  { name: "compatibility without headers", method: "GET", target: "/v1/compatibility", headers: {} },
  { name: "compatibility v9", method: "GET", target: "/v1/compatibility", headers: V9 },
  { name: "identity without protocol headers", method: "GET", target: "/v1/identity", headers: {} },
  {
    name: "identity with a bad protocol",
    method: "GET",
    target: "/v1/identity",
    headers: { "CodeBot-Protocol-Version": "abc", "CodeBot-App-Version": APP_VERSION },
  },
  {
    name: "identity with a future protocol",
    method: "GET",
    target: "/v1/identity",
    headers: { "CodeBot-Protocol-Version": "99", "CodeBot-App-Version": APP_VERSION },
  },
  { name: "identity", method: "GET", target: "/v1/identity", headers: V9 },
  { name: "identity proof", method: "GET", target: "/v1/identity?challenge=abc", headers: V9 },
  {
    name: "invitation preview of an unknown token",
    method: "POST",
    target: "/v1/invitations/preview",
    headers: V9,
    body: JSON.stringify({ inviteToken: "tok_unknown" }),
  },
  {
    name: "sign in with a wrong password",
    method: "POST",
    target: "/v1/auth/login",
    headers: V9,
    body: JSON.stringify({ username: OWNER.username, password: "wrong" }),
  },
  {
    name: "sign in without a user name",
    method: "POST",
    target: "/v1/auth/login",
    headers: V9,
    body: JSON.stringify({ password: "x" }),
  },
  { name: "sign in with bad JSON", method: "POST", target: "/v1/auth/login", headers: V9, body: "{not json" },
  {
    name: "sign in with a body over the limit",
    method: "POST",
    target: "/v1/auth/login",
    headers: V9,
    bodySize: 1024 * 1024 + 1,
  },
  {
    name: "account sign in",
    method: "POST",
    target: "/v1/auth/account",
    headers: V9,
    body: JSON.stringify({ accountTicket: "t" }),
  },
  { name: "sign in", method: "POST", target: "/v1/auth/login", headers: V9, body: login },
  {
    name: "join",
    method: "POST",
    target: "/v1/join",
    headers: V9,
    body: JSON.stringify({ inviteToken: "<invite>", username: "member.one", password: "member password 1" }),
  },
  // The account routes (`redeemCentralTicket`).
  {
    name: "account join, unknown ticket",
    method: "POST",
    target: "/v1/join/account",
    headers: V9,
    body: JSON.stringify({ accountTicket: "ticket-none", inviteToken: "<accountInvite>" }),
  },
  {
    name: "account join, account service down",
    method: "POST",
    target: "/v1/join/account",
    headers: V9,
    body: JSON.stringify({ accountTicket: "ticket-fail", inviteToken: "<accountInvite>" }),
  },
  {
    name: "account join without a ticket",
    method: "POST",
    target: "/v1/join/account",
    headers: V9,
    body: JSON.stringify({ inviteToken: "<accountInvite>" }),
  },
  {
    name: "account join without an invitation",
    method: "POST",
    target: "/v1/join/account",
    headers: V9,
    body: JSON.stringify({ accountTicket: "ticket-new" }),
  },
  {
    name: "account join, used invitation",
    method: "POST",
    target: "/v1/join/account",
    headers: V9,
    body: JSON.stringify({ accountTicket: "ticket-new", inviteToken: "<invite>" }),
  },
  {
    name: "account join, invitation of another email",
    method: "POST",
    target: "/v1/join/account",
    headers: V9,
    body: JSON.stringify({ accountTicket: "ticket-new", inviteToken: "<emailInvite>" }),
  },
  {
    name: "account join",
    method: "POST",
    target: "/v1/join/account",
    headers: V9,
    body: JSON.stringify({ accountTicket: "ticket-new", inviteToken: "<accountInvite>" }),
  },
  {
    name: "account join, invitation of this email",
    method: "POST",
    target: "/v1/join/account",
    headers: V9,
    body: JSON.stringify({ accountTicket: "ticket-invited", inviteToken: "<emailInvite>" }),
  },
  {
    name: "account sign in, member",
    method: "POST",
    target: "/v1/auth/account",
    headers: V9,
    body: JSON.stringify({ accountTicket: "ticket-new" }),
  },
  {
    name: "account sign in, unknown ticket",
    method: "POST",
    target: "/v1/auth/account",
    headers: V9,
    body: JSON.stringify({ accountTicket: "ticket-none" }),
  },
  {
    name: "account sign in, account service down",
    method: "POST",
    target: "/v1/auth/account",
    headers: V9,
    body: JSON.stringify({ accountTicket: "ticket-fail" }),
  },
  { name: "members after account joins", method: "GET", target: "/v1/team/members", headers: OWNER_AUTH },
  { name: "me without a token", method: "GET", target: "/v1/me", headers: V9 },
  { name: "me with a wrong token", method: "GET", target: "/v1/me", headers: { ...V9, Authorization: "Bearer nope" } },
  { name: "me", method: "GET", target: "/v1/me", headers: OWNER_AUTH },
  { name: "presence", method: "GET", target: "/v1/team/presence", headers: OWNER_AUTH },
  { name: "members", method: "GET", target: "/v1/team/members", headers: OWNER_AUTH },
  { name: "members as a member", method: "GET", target: "/v1/team/members", headers: MEMBER_AUTH },
  { name: "invitations", method: "GET", target: "/v1/team/invites", headers: OWNER_AUTH },
  { name: "sessions", method: "GET", target: "/v1/team/sessions", headers: OWNER_AUTH },
  { name: "logo", method: "GET", target: "/v1/team/logo", headers: OWNER_AUTH },
  { name: "events over HTTP", method: "GET", target: "/v1/events", headers: OWNER_AUTH },
  { name: "remote mac", method: "GET", target: "/v1/host/remote-mac", headers: OWNER_AUTH },
  { name: "an unknown route", method: "GET", target: "/v1/no-such-route", headers: OWNER_AUTH },
  { name: "revoke an unknown invitation", method: "DELETE", target: "/v1/team/invites/nope", headers: OWNER_AUTH },
  {
    name: "change the owner",
    method: "PATCH",
    target: "/v1/team/members/nope",
    headers: OWNER_AUTH,
    body: JSON.stringify({ role: "boss" }),
  },
  {
    name: "password with a wrong current password",
    method: "POST",
    target: "/v1/auth/password",
    headers: OWNER_AUTH,
    body: JSON.stringify({ currentPassword: "wrong", newPassword: "another long password" }),
  },
  // `routeDirect`.
  { name: "direct threads, none", method: "GET", target: "/v1/direct/threads", headers: OWNER_AUTH },
  { name: "direct threads without a token", method: "GET", target: "/v1/direct/threads", headers: V9 },
  {
    name: "direct message to oneself",
    method: "POST",
    target: "/v1/direct/messages",
    headers: OWNER_AUTH,
    body: send_("<owner>", "hi", "c0"),
  },
  {
    name: "direct message to nobody",
    method: "POST",
    target: "/v1/direct/messages",
    headers: OWNER_AUTH,
    body: send_("nobody", "hi", "c0"),
  },
  {
    name: "direct message without text",
    method: "POST",
    target: "/v1/direct/messages",
    headers: OWNER_AUTH,
    body: JSON.stringify({ memberId: "<member>", clientMessageId: "c0" }),
  },
  {
    name: "direct message with empty text",
    method: "POST",
    target: "/v1/direct/messages",
    headers: OWNER_AUTH,
    body: send_("<member>", "", "c0"),
  },
  {
    name: "direct message",
    method: "POST",
    target: "/v1/direct/messages",
    headers: OWNER_AUTH,
    body: send_("<member>", "Hello there", "c1"),
  },
  {
    name: "direct message again (same client id)",
    method: "POST",
    target: "/v1/direct/messages",
    headers: OWNER_AUTH,
    body: send_("<member>", "Hello there", "c1"),
  },
  {
    name: "direct reply",
    method: "POST",
    target: "/v1/direct/messages",
    headers: MEMBER_AUTH,
    body: send_("<owner>", "Hi! Ünïcödé 👋", "c2"),
  },
  {
    name: "direct message three",
    method: "POST",
    target: "/v1/direct/messages",
    headers: OWNER_AUTH,
    body: send_("<member>", "third", "c3"),
  },
  { name: "direct threads", method: "GET", target: "/v1/direct/threads", headers: OWNER_AUTH },
  { name: "direct threads of the member", method: "GET", target: "/v1/direct/threads", headers: MEMBER_AUTH },
  { name: "direct conversation", method: "GET", target: "/v1/direct/conversations/<member>", headers: OWNER_AUTH },
  {
    name: "direct conversation with nobody",
    method: "GET",
    target: "/v1/direct/conversations/nobody",
    headers: OWNER_AUTH,
  },
  {
    name: "direct conversation with oneself",
    method: "GET",
    target: "/v1/direct/conversations/<owner>",
    headers: OWNER_AUTH,
  },
  {
    name: "direct page latest",
    method: "GET",
    target: "/v1/direct/conversations/<member>/page?limit=2",
    headers: OWNER_AUTH,
  },
  {
    name: "direct page default",
    method: "GET",
    target: "/v1/direct/conversations/<member>/page",
    headers: MEMBER_AUTH,
  },
  {
    name: "direct page before",
    method: "GET",
    target: "/v1/direct/conversations/<member>/page?limit=1&before=eyJ2ZXJzaW9uIjoxLCJzZXF1ZW5jZSI6M30",
    headers: OWNER_AUTH,
  },
  {
    name: "direct page with a bad cursor",
    method: "GET",
    target: "/v1/direct/conversations/<member>/page?before=nope",
    headers: OWNER_AUTH,
  },
  {
    name: "direct page with two anchors",
    method: "GET",
    target: "/v1/direct/conversations/<member>/page?before=a&around=b",
    headers: OWNER_AUTH,
  },
  {
    name: "direct page around an unknown message",
    method: "GET",
    target: "/v1/direct/conversations/<member>/page?around=nope",
    headers: OWNER_AUTH,
  },
  {
    name: "direct page limit 0",
    method: "GET",
    target: "/v1/direct/conversations/<member>/page?limit=0",
    headers: OWNER_AUTH,
  },
  {
    name: "direct page limit 101",
    method: "GET",
    target: "/v1/direct/conversations/<member>/page?limit=101",
    headers: OWNER_AUTH,
  },
  {
    name: "direct page limit 1.5",
    method: "GET",
    target: "/v1/direct/conversations/<member>/page?limit=1.5",
    headers: OWNER_AUTH,
  },
  {
    name: "direct page limit hex",
    method: "GET",
    target: "/v1/direct/conversations/<member>/page?limit=0x2",
    headers: OWNER_AUTH,
  },
  {
    name: "direct read",
    method: "POST",
    target: "/v1/direct/conversations/<owner>/read",
    headers: MEMBER_AUTH,
    body: JSON.stringify({ throughSequence: 1 }),
  },
  {
    name: "direct read beyond the end",
    method: "POST",
    target: "/v1/direct/conversations/<owner>/read",
    headers: MEMBER_AUTH,
    body: JSON.stringify({ throughSequence: 99 }),
  },
  {
    name: "direct read with a text boundary",
    method: "POST",
    target: "/v1/direct/conversations/<owner>/read",
    headers: MEMBER_AUTH,
    body: JSON.stringify({ throughSequence: "1" }),
  },
  {
    name: "direct read with a fraction",
    method: "POST",
    target: "/v1/direct/conversations/<owner>/read",
    headers: MEMBER_AUTH,
    body: JSON.stringify({ throughSequence: 1.5 }),
  },
  {
    name: "direct conversation after reading",
    method: "GET",
    target: "/v1/direct/conversations/<owner>",
    headers: MEMBER_AUTH,
  },
  {
    name: "direct conversation, extra segment",
    method: "GET",
    target: "/v1/direct/conversations/<member>/other",
    headers: OWNER_AUTH,
  },
  {
    name: "direct conversation, bad id",
    method: "GET",
    target: "/v1/direct/conversations/%E0%A4%A",
    headers: OWNER_AUTH,
  },
  {
    name: "events upgrade without the socket protocol",
    method: "GET",
    target: "/v1/events",
    headers: { ...UPGRADE },
    upgrade: true,
  },
  {
    name: "events upgrade without a token",
    method: "GET",
    target: "/v1/events",
    headers: { ...UPGRADE, "Sec-WebSocket-Protocol": "codebot-team-v1" },
    upgrade: true,
  },
  {
    name: "upgrade of another path",
    method: "GET",
    target: "/v1/other",
    headers: { ...UPGRADE, "Sec-WebSocket-Protocol": "codebot-team-v1, codebot-token.<token>" },
    upgrade: true,
  },
  {
    name: "remote desktop upgrade",
    method: "GET",
    target: "/v1/remote-desktop",
    headers: { ...UPGRADE, "Sec-WebSocket-Protocol": "codebot-team-v1, codebot-token.<token>" },
    upgrade: true,
  },
  { name: "sign out", method: "POST", target: "/v1/auth/logout", headers: OWNER_AUTH },
  { name: "me after sign out", method: "GET", target: "/v1/me", headers: OWNER_AUTH },
];

const values = new Map<string, string>([
  ["<invite>", invite.token],
  ["<emailInvite>", emailInvite.token],
  ["<accountInvite>", accountInvite.token],
]);
const fill = (text: string) => [...values].reduce((out, [name, value]) => out.split(name).join(value), text);

function send(entry: Entry): Promise<{ status: number; headers: Record<string, string>; body: string }> {
  const headers = Object.fromEntries(Object.entries(entry.headers).map(([key, value]) => [key, fill(value)]));
  const body =
    entry.bodySize === undefined
      ? entry.body === undefined
        ? undefined
        : fill(entry.body)
      : " ".repeat(entry.bodySize);
  return new Promise((resolve, reject) => {
    const request = httpRequest(
      {
        host: "127.0.0.1",
        port,
        method: entry.method,
        path: fill(entry.target),
        headers: { ...headers, ...(body === undefined ? {} : { "Content-Type": "application/json" }) },
      },
      (response) => {
        const chunks: Buffer[] = [];
        response.on("data", (chunk: Buffer) => chunks.push(chunk));
        response.on("end", () => {
          const kept: Record<string, string> = {};
          for (const name of ["content-type", "cache-control", "x-content-type-options"]) {
            const value = response.headers[name];
            if (typeof value === "string") kept[name] = value;
          }
          resolve({ status: response.statusCode ?? 0, headers: kept, body: Buffer.concat(chunks).toString("utf8") });
        });
      },
    );
    request.on("upgrade", (response, socket) => {
      socket.destroy();
      resolve({ status: response.statusCode ?? 0, headers: {}, body: "" });
    });
    request.on("error", (error) => {
      // A refused upgrade: Node reads the raw status line the server wrote before it closed the socket.
      reject(error);
    });
    if (body !== undefined) request.write(body);
    request.end();
  });
}

function normalize(text: string): string {
  return [...values]
    .reduce((out, [name, value]) => out.split(value).join(name), text)
    .replace(/[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}/g, "<uuid>")
    .replace(/\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d\.\d{3}Z/g, "<time>")
    .replace(/dm-[0-9a-f]{32}/g, "<thread>")
    .replace(/"sessionToken":"[A-Za-z0-9_-]+"/g, '"sessionToken":"<session>"');
}

const recorded = [];
for (const entry of entries) {
  const answer = await send(entry).catch((error: Error & { code?: string }) => ({
    status: -1,
    headers: {},
    body: String(error.code ?? error.message),
  }));
  if (entry.name === "sign in") {
    const signedIn = JSON.parse(answer.body);
    values.set("<token>", signedIn.sessionToken);
    values.set("<owner>", signedIn.member.id);
  }
  if (entry.name === "join") {
    const joined = JSON.parse(answer.body);
    values.set("<memberToken>", joined.sessionToken);
    values.set("<member>", joined.member.id);
  }
  recorded.push({
    ...entry,
    status: answer.status,
    responseHeaders: answer.headers,
    responseBody: normalize(answer.body),
  });
  process.stderr.write(`${entry.name}: ${answer.status}\n`);
}
// The `/v1/events` socket: each step, then the frames each open socket got and how it closed.
const { WebSocket } = await import("ws");
type Who = "owner" | "member";
type Step =
  | { name: string; open: Who; token: string }
  | { name: string; socket: Who; text: string }
  | { name: string; socket: Who; binary: true }
  | { name: string; socket: Who; close: true }
  | { name: string; http: Entry }
  | { name: string; stop: true };
const OWNER_CAPS = ["direct-messages", "chat-colors-v1", "host-appearance-v1"];
const MEMBER_CAPS = [...OWNER_CAPS, "open-providers-v1", "local-providers-v3", "local-providers-v2", "local-providers"];
const scope = (capabilities: string[]) =>
  JSON.stringify({ type: "agent-event-scope", includeConversations: false, capabilities });
const typing = (recipientMemberId: string, typing: boolean) =>
  JSON.stringify({ type: "team-direct-typing", recipientMemberId, typing });
const steps: Step[] = [
  {
    name: "owner signs in again",
    http: { name: "sign in again", method: "POST", target: "/v1/auth/login", headers: V9, body: login },
  },
  { name: "owner opens the socket", open: "owner", token: "<token2>" },
  { name: "owner declares its capabilities", socket: "owner", text: scope(OWNER_CAPS) },
  { name: "member opens the socket", open: "member", token: "<memberToken>" },
  { name: "member declares its capabilities", socket: "member", text: scope(MEMBER_CAPS) },
  { name: "member starts typing to the owner", socket: "member", text: typing("<owner>", true) },
  { name: "member types again", socket: "member", text: typing("<owner>", true) },
  {
    name: "owner sends a direct message",
    http: {
      name: "direct message over the socket",
      method: "POST",
      target: "/v1/direct/messages",
      headers: { ...V9, Authorization: "Bearer <token2>" },
      body: send_("<member>", "Hello over the socket", "socket-1"),
    },
  },
  { name: "member stops typing", socket: "member", text: typing("<owner>", false) },
  { name: "member types to itself", socket: "member", text: typing("<member>", true) },
  { name: "member reopens the socket", open: "member", token: "<memberToken>" },
  {
    name: "member types in an agent chat",
    socket: "member",
    text: '{"type":"team-typing","botId":"agent-x","typing":true}',
  },
  {
    name: "member types there again",
    socket: "member",
    text: '{"type":"team-typing","botId":"agent-x","typing":true}',
  },
  {
    name: "member stops typing in the agent chat",
    socket: "member",
    text: '{"type":"team-typing","botId":null,"typing":false}',
  },
  {
    name: "member types without an agent",
    socket: "member",
    text: '{"type":"team-typing","botId":null,"typing":true}',
  },
  { name: "member reopens the socket after the typing state", open: "member", token: "<memberToken>" },
  { name: "member sends a binary frame", socket: "member", binary: true },
  { name: "member reopens the socket again", open: "member", token: "<memberToken>" },
  { name: "member sends text that is not JSON", socket: "member", text: "not json" },
  { name: "member opens a socket once more", open: "member", token: "<memberToken>" },
  { name: "member declares its capabilities again", socket: "member", text: scope(MEMBER_CAPS) },
  { name: "owner closes the socket", socket: "owner", close: true },
  {
    name: "member signs out with the socket open",
    http: { name: "member sign out", method: "POST", target: "/v1/auth/logout", headers: MEMBER_AUTH },
  },
  { name: "owner opens the socket again", open: "owner", token: "<token2>" },
  { name: "the host stops", stop: true },
];
const sockets = new Map<Who, InstanceType<typeof WebSocket>>();
const frames: Record<Who, string[]> = { owner: [], member: [] };
const closes: Partial<Record<Who, [number, string]>> = {};
const settle = () => new Promise((resolve) => setTimeout(resolve, 300));
const recordedEvents = [];
for (const step of steps) {
  let http: { status: number; body: string } | undefined;
  if ("http" in step) {
    const answer = await send(step.http);
    if (step.http.name === "sign in again") values.set("<token2>", JSON.parse(answer.body).sessionToken);
    http = { status: answer.status, body: normalize(answer.body) };
  } else if ("stop" in step) {
    await Effect.runPromise(server.stop());
  } else if ("open" in step) {
    const who = step.open;
    const socket = new WebSocket(`ws://127.0.0.1:${port}/v1/events`, [
      "codebot-team-v1",
      `codebot-token.${fill(step.token)}`,
    ]);
    socket.on("message", (data) => frames[who].push(String(data)));
    socket.on("close", (code, reason) => {
      closes[who] = [code, String(reason)];
    });
    await new Promise((resolve, reject) => {
      socket.once("open", resolve);
      socket.once("error", reject);
    });
    sockets.set(who, socket);
  } else {
    const socket = sockets.get(step.socket);
    if (!socket) throw new Error(`No socket for ${step.socket}`);
    if ("text" in step) socket.send(fill(step.text));
    else if ("binary" in step) socket.send(Buffer.from([1, 2, 3]), { binary: true });
    else socket.close(1000);
  }
  await settle();
  recordedEvents.push({
    ...step,
    ...(http ? { status: http.status, responseBody: http.body } : {}),
    frames: { owner: frames.owner.splice(0).map(normalize), member: frames.member.splice(0).map(normalize) },
    closed: { ...closes },
  });
  for (const who of Object.keys(closes) as Who[]) delete closes[who];
  process.stderr.write(`${step.name}\n`);
}
for (const socket of sockets.values()) socket.terminate();

await runCauseEffect(agents.stop());
database.close();
chatDatabase.close();
writeFileSync(
  join(import.meta.dirname, "../tests/fixtures/team-api.json"),
  `${JSON.stringify({ appVersion: APP_VERSION, owner: OWNER, inviteTokens: Object.fromEntries([...values].filter(([name]) => name.endsWith("nvite>"))), teamFile: teamFileText, entries: recorded, events: recordedEvents }, null, 1)}\n`,
);
rmSync(root, { recursive: true, force: true });
process.exit(0);
