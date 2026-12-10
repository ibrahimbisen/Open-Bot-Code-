// biome-ignore-all lint: fixture recorder, run by hand with bun.
// Records the TypeScript Team API server (`src/main/team-api-server.ts`, a real `TeamApiServer` on a loopback port with
// a real `TeamStore`) answering one list of HTTP requests, as `scripts/team-api-routes-e2e.ts` drives it. Writes
// `tests/fixtures/team-api.json` (the requests, the answers, and the team file the server used);
// `tests/api_server.rs` (`the_answers_match_the_typescript_recording`) replays it against the Rust server on the
// same team file. Run:
//   $OBC/tools/heavy.sh ~/.bun/bin/bun crates/host/tools/record-team-api.ts
// Placeholders: the session token (`<token>`), UUIDs (`<uuid>`) and ISO times (`<time>`), in both recordings.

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
  { name: "me without a token", method: "GET", target: "/v1/me", headers: V9 },
  { name: "me with a wrong token", method: "GET", target: "/v1/me", headers: { ...V9, Authorization: "Bearer nope" } },
  { name: "me", method: "GET", target: "/v1/me", headers: { ...V9, Authorization: BEARER } },
  { name: "presence", method: "GET", target: "/v1/team/presence", headers: { ...V9, Authorization: BEARER } },
  { name: "members", method: "GET", target: "/v1/team/members", headers: { ...V9, Authorization: BEARER } },
  { name: "invitations", method: "GET", target: "/v1/team/invites", headers: { ...V9, Authorization: BEARER } },
  { name: "sessions", method: "GET", target: "/v1/team/sessions", headers: { ...V9, Authorization: BEARER } },
  { name: "logo", method: "GET", target: "/v1/team/logo", headers: { ...V9, Authorization: BEARER } },
  { name: "events over HTTP", method: "GET", target: "/v1/events", headers: { ...V9, Authorization: BEARER } },
  { name: "remote mac", method: "GET", target: "/v1/host/remote-mac", headers: { ...V9, Authorization: BEARER } },
  { name: "an unknown route", method: "GET", target: "/v1/no-such-route", headers: { ...V9, Authorization: BEARER } },
  {
    name: "revoke an unknown invitation",
    method: "DELETE",
    target: "/v1/team/invites/nope",
    headers: { ...V9, Authorization: BEARER },
  },
  {
    name: "change the owner",
    method: "PATCH",
    target: "/v1/team/members/nope",
    headers: { ...V9, Authorization: BEARER },
    body: JSON.stringify({ role: "boss" }),
  },
  {
    name: "password with a wrong current password",
    method: "POST",
    target: "/v1/auth/password",
    headers: { ...V9, Authorization: BEARER },
    body: JSON.stringify({ currentPassword: "wrong", newPassword: "another long password" }),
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
  { name: "sign out", method: "POST", target: "/v1/auth/logout", headers: { ...V9, Authorization: BEARER } },
  { name: "me after sign out", method: "GET", target: "/v1/me", headers: { ...V9, Authorization: BEARER } },
];

function send(entry: Entry, token: string): Promise<{ status: number; headers: Record<string, string>; body: string }> {
  const headers = Object.fromEntries(
    Object.entries(entry.headers).map(([key, value]) => [key, value.replace("<token>", token)]),
  );
  const body = entry.bodySize === undefined ? entry.body : " ".repeat(entry.bodySize);
  return new Promise((resolve, reject) => {
    const request = httpRequest(
      {
        host: "127.0.0.1",
        port,
        method: entry.method,
        path: entry.target,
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

function normalize(text: string, token: string): string {
  return (token ? text.split(token).join("<token>") : text)
    .replace(/[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}/g, "<uuid>")
    .replace(/\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d\.\d{3}Z/g, "<time>");
}

let token = "";
const recorded = [];
for (const entry of entries) {
  const answer = await send(entry, token).catch((error: Error & { code?: string }) => ({
    status: -1,
    headers: {},
    body: String(error.code ?? error.message),
  }));
  if (entry.name === "sign in") token = JSON.parse(answer.body).sessionToken;
  recorded.push({
    ...entry,
    status: answer.status,
    responseHeaders: answer.headers,
    responseBody: normalize(answer.body, token),
  });
  process.stderr.write(`${entry.name}: ${answer.status}\n`);
}
await Effect.runPromise(server.stop());
await runCauseEffect(agents.stop());
database.close();
writeFileSync(
  join(import.meta.dirname, "../tests/fixtures/team-api.json"),
  `${JSON.stringify({ appVersion: APP_VERSION, owner: OWNER, teamFile: teamFileText, entries: recorded }, null, 1)}\n`,
);
rmSync(root, { recursive: true, force: true });
process.exit(0);
