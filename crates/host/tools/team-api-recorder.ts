// biome-ignore-all lint: fixture recorder, run by hand with bun.
// The setup of the route-group recorders of SRV3 (`record-team-api-<group>.ts`): the Electron boundary stub, a real
// `TeamApiServer` on a loopback port with a real `TeamStore` (owner and one member invitation), the data under
// `$OBC/data/srv3/` (removed at the end), and the request/normalize/write steps of `record-team-api.ts`.
// Import it first (it installs the `electron` stub before the app modules load).
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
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

export { APP_VERSION, Effect, OWNER, runCauseEffect };

const unused = () => Effect.die(new Error("Not used by this recording."));
const inert = (answers: Record<string, unknown>) =>
  new Proxy(
    {},
    {
      get: (_target, key) =>
        typeof key === "string" && key in answers
          ? answers[key]
          : key === "then"
            ? undefined
            : key === "onChanged" || key === "onControlChanged" || key === "onDocumentChanged"
              ? () => () => {}
              : unused,
    },
  );
const agentBrowser = inert({
  listTabs: () => [],
  toolCanUseTab: () => false,
  userControlTabFor: () => null,
  agentTab: () => null,
  close: () => Effect.void,
  clearAgentSession: () => Effect.void,
});
const teamBrowser = inert({
  listTabs: () => [],
  getControlState: () => ({ sessions: [] }),
  getDisplayState: () => ({ tabs: [], activeTabId: null }),
  isPrivate: () => false,
  releaseUserControlHeldBy: () => {},
  releaseUserControl: () => {},
  releaseUserControlRefused: () => {},
});

const obc = process.env.OBC;
if (!obc) throw new Error("Set OBC (source $OBC/tools/env.sh): the data goes under $OBC/data/srv3/.");
mkdirSync(join(obc, "data", "srv3"), { recursive: true });
export const root = mkdtempSync(join(obc, "data", "srv3", "record-team-api-"));
export const userData = join(root, "user-data");
const database = new CodeBotDatabase(userData);
const agentStore = new AgentStore(userData, join(root, "home"), database);
const mailbox = new MailboxStore(userData, agentStore.sharedRoot, agentStore.database);
const sidebar = new SidebarLayoutStore(join(userData, "sidebar-layout.json"));
const team = new TeamStore(join(userData, "codebot-team-server-v2.json"));
await runCauseEffect(sidebar.initialize());
await runCauseEffect(agentStore.initialize());
await runCauseEffect(mailbox.initialize());
await runCauseEffect(team.initialize());
await runCauseEffect(team.configure("Test Server", OWNER.username, OWNER.password));
const invite = await runCauseEffect(team.createInvite("member"));
const agents = new AgentService({ store: agentStore, mailbox, browser: agentBrowser as never, sidebarLayout: sidebar });

export interface Entry {
  name: string;
  method: string;
  target: string;
  headers: Record<string, string>;
  body?: string;
}

export const V9 = { "CodeBot-Protocol-Version": "9", "CodeBot-App-Version": APP_VERSION };
/** The headers of the owner (`<token>`) or the member (`<memberToken>`) with these capabilities. */
export const owner = (capabilities?: string) => ({
  ...V9,
  Authorization: "Bearer <token>",
  ...(capabilities === undefined ? {} : { "CodeBot-Capabilities": capabilities }),
});
export const member = (capabilities?: string) => ({
  ...V9,
  Authorization: "Bearer <memberToken>",
  ...(capabilities === undefined ? {} : { "CodeBot-Capabilities": capabilities }),
});
export const post = (name: string, target: string, body: unknown, headers: Record<string, string>): Entry => ({
  name,
  method: "POST",
  target,
  headers,
  body: typeof body === "string" ? body : JSON.stringify(body),
});
/** "sign in" (`<token>`) and "join" (`<memberToken>`): the first two entries of every recording. */
export const SIGN_IN: Entry[] = [
  post("sign in", "/v1/auth/login", OWNER, V9),
  post("join", "/v1/join", { inviteToken: "<invite>", username: "member.one", password: "member password 1" }, V9),
];

export const values = new Map<string, string>([["<invite>", invite.token]]);
const fill = (text: string) => [...values].reduce((out, [name, value]) => out.split(name).join(value), text);

/** Runs a `TeamApiServer` with `options` (beside the base ones), sends `entries`, writes the fixture. `after` sees each
 * answer (to name values for the next requests). */
export async function record(
  fixture: string,
  options: Record<string, unknown>,
  entries: Entry[],
  after: (entry: Entry, body: string) => void = () => {},
): Promise<never> {
  const server = new TeamApiServer({
    store: team,
    agents,
    mailbox,
    browser: teamBrowser as never,
    sidebarLayout: sidebar,
    appVersion: APP_VERSION,
    ...options,
  });
  const port = await Effect.runPromise(server.start());
  const recorded = [];
  for (const entry of entries) {
    const answer = await send(port, entry);
    if (entry.name === "sign in") values.set("<token>", JSON.parse(answer.body).sessionToken);
    if (entry.name === "join") values.set("<memberToken>", JSON.parse(answer.body).sessionToken);
    after(entry, answer.body);
    recorded.push({
      ...entry,
      status: answer.status,
      responseHeaders: answer.headers,
      responseBody: normalize(answer.body),
    });
    process.stderr.write(`${entry.name}: ${answer.status}\n`);
  }
  await Effect.runPromise(server.stop());
  await runCauseEffect(agents.stop());
  database.close();
  writeFileSync(
    join(import.meta.dirname, "../tests/fixtures", fixture),
    `${JSON.stringify({ appVersion: APP_VERSION, owner: OWNER, entries: recorded }, null, 1)}\n`,
  );
  rmSync(root, { recursive: true, force: true });
  process.exit(0);
}

function send(port: number, entry: Entry): Promise<{ status: number; headers: Record<string, string>; body: string }> {
  const headers = Object.fromEntries(Object.entries(entry.headers).map(([key, value]) => [key, fill(value)]));
  const body = entry.body === undefined ? undefined : fill(entry.body);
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
    request.on("error", reject);
    if (body !== undefined) request.write(body);
    request.end();
  });
}

/** The placeholders of the answers (the Rust replay applies the same ones). */
function normalize(text: string): string {
  return [...values]
    .reduce((out, [name, value]) => out.split(value).join(name), text)
    .replace(/[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}/g, "<uuid>")
    .replace(/\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d\.\d{3}Z/g, "<time>")
    .replace(/"sessionToken":"[A-Za-z0-9_-]+"/g, '"sessionToken":"<session>"')
    .replace(/"code":"\d+"/g, '"code":"<code>"')
    .replace(/"remainingMs":\d+/g, '"remainingMs":"<remainingMs>"');
}
