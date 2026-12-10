// biome-ignore-all lint: fixture recorder, run by hand with bun.
// Records `RemoteServerManager`'s attachment cache, file and transfer helpers and `setAgentNotificationLevel`
// (the methods other groups call through the shared `RemoteServers` service) against a fake host, into
// `tests/fixtures/servers_files.json`. `tests/servers_files_parity.rs` replays it through the Rust `RemoteServers`
// impl. Run from the repository root (a temporary folder only):
//   TZ=UTC $OBC/tools/heavy.sh bun --preload ./crates/servers/tests/ts/srv1b-electron-stub.ts \
//     crates/servers/tests/ts/record-srv1-files.ts
import { createHash, createPrivateKey, createPublicKey, sign } from "node:crypto";
import { existsSync, mkdtempSync, readdirSync, readFileSync, rmSync, statSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { Effect } from "effect";
import { createInviteUrl } from "../../../../packages/contracts/src/invite-links";
import { IPC_ENDPOINTS } from "../../../../packages/contracts/src/ipc";
import { errorReference } from "../../../../packages/user-errors/src/reference";
import { runCauseEffect } from "../../../../src/backend/effect-boundary";
import {
  AgentNotificationLevelStore,
  OWNER_NOTIFICATION_KEY,
} from "../../../../src/main/agent-notification-level-store";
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
const INVITE_TOKEN = "invite-token-0123456789abcdef0123456789";
const SESSION_TOKEN = "session-token-0123456789";

const MEMBER = {
  id: "m-2",
  username: "max",
  email: "max@example.com",
  name: "Max",
  avatarUrl: null,
  role: "admin",
  createdAt: "2026-01-01T00:00:00.000Z",
  disabled: false,
};
const IMPORT_AGENT = {
  key: "a".repeat(64),
  name: "Scout",
  title: "Researcher",
  description: "Finds things.",
  avatarUrl: "data:image/png;base64,AAAA",
  skillCount: 1,
  routineCount: 0,
  memoryCount: 2,
  fileCount: 3,
  fileBytes: 40,
  nameExists: false,
};
const IMPORT_PREVIEW = {
  token: "import-token-1",
  sourceApp: "CodeBot",
  exportedAt: "2026-01-05T00:00:00.000Z",
  agents: [IMPORT_AGENT],
  channels: [],
  warnings: [],
};
const TRANSFER_PREVIEW = {
  token: "transfer-token-1",
  appVersion: "9.9.9",
  exportedAt: null,
  agents: [IMPORT_AGENT],
  hasSettings: true,
  hasServerPreferences: false,
  warnings: ["Some settings stay behind."],
};

type Route = {
  status: number;
  body?: unknown;
  raw?: string;
  rawBase64?: string;
  headers?: Record<string, string>;
  hold?: boolean;
};

const LOGO_VERSION = "logo-1";
const PNG = Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x01]).toString("base64");
const JPEG = Buffer.from([0xff, 0xd8, 0xff, 0xe0, 0x00]).toString("base64");

const ROUTES: Record<string, Route> = {
  "GET /v1/compatibility": {
    status: 200,
    body: {
      appVersion: "9.9.9",
      protocol: { minimum: 1, maximum: 7 },
      capabilities: ["member-leave-v1", "agent-notification-levels-v1", "attachment-preview-v1", "channel-picture-v1"],
    },
  },
  "POST /v1/join/account": {
    status: 200,
    body: { member: MEMBER, sessionToken: SESSION_TOKEN, sessionExpiresAt: "2026-03-01T00:00:00.000Z" },
  },
  "POST /v1/attachments?name=a+b%C3%A9.png&mime=image%2Fpng": {
    status: 200,
    body: {
      id: "att-1",
      name: "a bé.png",
      size: 9,
      kind: "image",
      mimeType: "image/png",
      previewKind: "image",
      previewUrl: null,
    },
  },
  "POST /v1/attachments?name=notes.txt&mime=application%2Foctet-stream": {
    status: 200,
    body: {
      id: "att-4",
      name: "notes.txt",
      size: 5,
      kind: "file",
      mimeType: "application/octet-stream",
      previewKind: "none",
      previewUrl: null,
    },
  },
  "GET /v1/attachments/att-2": {
    status: 200,
    raw: "hello there",
    headers: { "content-type": "text/plain", "content-disposition": 'attachment; filename="note.txt"' },
  },
  "GET /v1/attachments/att-3": {
    status: 200,
    raw: "12345",
    headers: { "content-disposition": "attachment; filename*=UTF-8''r%C3%A9sum%C3%A9.pdf" },
  },
  "GET /v1/attachments/att%20slow": { status: 200, raw: "abc", hold: true, headers: { "content-type": "text/plain" } },
  "GET /v1/attachments/att-2/preview": { status: 200, raw: "small", headers: { "content-type": "image/webp" } },
  "GET /v1/attachments/att-5/preview": { status: 200, raw: "tiny" },
  "GET /v1/shared-files?path=docs%2Fa+b.txt": {
    status: 200,
    raw: "shared text",
    headers: { "content-type": "text/plain", "content-disposition": 'attachment; filename="a b.txt"' },
  },
  "GET /v1/shared-files?path=docs%2Fplain.md": { status: 200, raw: "# plain" },
  "GET /v1/workspace-files?botId=a-1&path=notes%2F%C3%BC.md&exact=1": {
    status: 200,
    raw: "workspace",
    headers: { "content-type": "text/markdown" },
  },
  "GET /v1/workspace-files?botId=a-1&path=notes%2Fb.md": { status: 200, raw: "bee" },
  "GET /v1/agents/a-1/avatar?v=3": {
    status: 200,
    rawBase64: PNG,
    headers: { "content-type": "image/png; charset=binary" },
  },
  "GET /v1/agents/a-1/avatar": { status: 200, rawBase64: PNG },
  "GET /v1/channels/image?channelId=c-1&v=7": {
    status: 200,
    rawBase64: JPEG,
    headers: { "content-type": "image/jpeg" },
  },
  "GET /v1/channels/image?channelId=c-2&v=1": { status: 200, raw: "nope", headers: { "content-type": "image/png" } },
  "GET /v1/team/logo?v=logo-1": { status: 200, rawBase64: PNG, headers: { "content-type": " image/png " } },
  "POST /v1/agent-import/stage": { status: 200, body: IMPORT_PREVIEW },
  "POST /v1/agent-import/v2/open": { status: 200, body: { uploadId: "u-1" } },
  "POST /v1/agent-import/v2/chunk?upload=u-1&offset=0": { status: 200, body: { received: 10 } },
  "POST /v1/agent-import/v2/stage": { status: 200, body: IMPORT_PREVIEW },
  "POST /v1/instance-transfer/stage": { status: 200, body: TRANSFER_PREVIEW },
  "POST /v1/instance-transfer/export": {
    status: 200,
    raw: "zip-bytes",
    headers: { "content-type": "application/zip" },
  },
  "POST /v1/instance-transfer-chunks/upload/chunk?uploadId=up-1&index=0&sha256=abc": {
    status: 200,
    body: { received: 4 },
  },
  "POST /v1/instance-transfer-chunks/export/chunk": {
    status: 200,
    raw: "part-2",
    headers: { "content-type": "application/octet-stream" },
  },
  "POST /v1/agent-notification-levels/set": {
    status: 200,
    body: { server: null, agents: [{ agentId: "a-1", level: "nothing" }] },
  },
};

const EVENTS_DELAY_MS = 100;
const SETTLE_MS = 160;
const HOLD_MS = 1500;
const STOP_AFTER_MS = 150;

const requests: unknown[] = [];
let overrides: Record<string, Route> = {};

function bodyRecord(contentType: string | null, bytes: Uint8Array): unknown {
  if (bytes.length === 0) return null;
  if (contentType?.includes("json")) return JSON.parse(Buffer.from(bytes).toString("utf8"));
  return { size: bytes.length, sha256: createHash("sha256").update(bytes).digest("hex") };
}

const host = Bun.serve({
  hostname: "127.0.0.1",
  port: 0,
  async fetch(request) {
    const url = new URL(request.url);
    const bytes = new Uint8Array(await request.arrayBuffer());
    const headers: Record<string, string> = {};
    for (const [name, value] of request.headers) {
      const key = name.toLowerCase();
      if (key === "authorization" || key === "content-type" || key.startsWith("codebot-")) headers[key] = value;
    }
    const query = url.pathname === "/v1/identity" ? "?challenge={challenge}" : url.search;
    requests.push({
      method: request.method,
      path: `${url.pathname}${query}`,
      body: bodyRecord(request.headers.get("content-type"), bytes),
      headers: sorted(headers),
    });
    if (url.pathname === "/v1/identity") {
      const challenge = url.searchParams.get("challenge") ?? "";
      return Response.json({
        serverId: SERVER_ID,
        publicKey: PUBLIC_KEY_PEM,
        serverName: "Fake Host",
        fingerprint: FINGERPRINT,
        enabledOnLaunch: true,
        challenge,
        signature: sign(null, Buffer.from(challenge), PRIVATE_KEY).toString("base64url"),
        logoVersion: LOGO_VERSION,
      });
    }
    if (url.pathname === "/v1/events") await Bun.sleep(EVENTS_DELAY_MS);
    const key = `${request.method} ${url.pathname}${url.search}`;
    const route = overrides[key] ?? ROUTES[key];
    if (!route) return Response.json({ error: "Not found." }, { status: 404 });
    if (route.status === 204) return new Response(null, { status: 204 });
    if (route.raw === undefined && route.rawBase64 === undefined)
      return Response.json(route.body, { status: route.status });
    const raw =
      route.rawBase64 === undefined
        ? new TextEncoder().encode(route.raw)
        : new Uint8Array(Buffer.from(route.rawBase64, "base64"));
    if (!route.hold) return new Response(raw, { status: route.status, headers: route.headers ?? {} });
    const stream = new ReadableStream({
      start(controller) {
        controller.enqueue(raw);
        setTimeout(() => {
          try {
            controller.close();
          } catch {}
        }, HOLD_MS);
      },
    });
    return new Response(stream, { status: route.status, headers: route.headers ?? {} });
  },
});
const API = `http://localhost:${host.port}`;

function sorted(record: Record<string, string>): Record<string, string> {
  return Object.fromEntries(Object.entries(record).sort(([left], [right]) => (left < right ? -1 : 1)));
}

/** Bytes as standard base64, as the Rust service gives attachment bytes. */
function plain(value: unknown): unknown {
  if (value instanceof Uint8Array) return Buffer.from(value).toString("base64");
  if (Array.isArray(value)) return value.map(plain);
  if (value && typeof value === "object")
    return Object.fromEntries(Object.entries(value).map(([key, item]) => [key, plain(item)]));
  return value;
}

function wire(value: unknown, scratch = ""): unknown {
  if (value === undefined) return null;
  let text = JSON.stringify(plain(value)).replaceAll(API, "{api}");
  if (scratch) text = text.replaceAll(scratch, "{scratch}");
  return JSON.parse(text);
}

const RUNTIME_ERRORS = [TypeError, SyntaxError, ReferenceError, RangeError];

/** As `trusted-ipc`'s `withReference`: the message and the reference the renderer would get. */
function errorOf(error: unknown) {
  const reference =
    error instanceof Error && !RUNTIME_ERRORS.some((type) => error instanceof type) ? errorReference(error) : null;
  return { message: error instanceof Error ? error.message : String(error), reference: reference ?? null };
}

async function invoke(channel: string, payload: unknown) {
  const listener = handlers.get(channel);
  if (!listener) throw new Error(`no handler for ${channel}`);
  try {
    return { result: wire(await listener(EVENT, payload)) };
  } catch (error) {
    const name = error instanceof Error ? error.name : "";
    const carried = /^Error\[ref:(.*)\]$/u.exec(name)?.[1] ?? null;
    return { error: { message: error instanceof Error ? error.message : String(error), reference: carried } };
  }
}

const settle = () => new Promise((done) => setTimeout(done, SETTLE_MS));
const text = (value: string) => new TextEncoder().encode(value);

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

function world(localLevels: boolean) {
  const scratch = mkdtempSync(join(tmpdir(), "srv1-files-record-"));
  const events: unknown[] = [];
  const progress: unknown[] = [];
  const cipher = {
    encrypt: (value: string) => Buffer.from(`sealed:${value}`),
    decrypt: (value: Buffer) => value.toString().replace(/^sealed:/u, ""),
  };
  const account = {
    createTeamAuthTicket: (serverId: string) => Effect.succeed(`ticket-${serverId}`),
    getEmail: () => " Olive@Example.COM ",
  };
  const levels = localLevels ? new AgentNotificationLevelStore(join(scratch, "levels.json")) : null;
  const manager = new RemoteServerManager(
    join(scratch, "codebot-remote-servers-v1.json"),
    cipher as any,
    account as any,
    {
      allowLocalDevelopmentInvites: true,
      appVersion: "1.2.3",
      ...(levels
        ? {
            localNotificationLevels: {
              snapshot: () => levels.snapshot(OWNER_NOTIFICATION_KEY),
              setServer: (level: any) => levels.setServer(OWNER_NOTIFICATION_KEY, level),
              setAgent: (input: any) => levels.set(OWNER_NOTIFICATION_KEY, input),
              subscribe: (listener: () => void) =>
                levels.subscribe((key) => {
                  if (key === OWNER_NOTIFICATION_KEY) listener();
                }),
            },
          }
        : {}),
    },
  );
  manager.on("changed", (servers) => events.push(wire(servers)));
  manager.on("attachmentDownload" as any, (value: unknown) => progress.push(wire(value)));
  const fakeHost = { getStatus: () => HOST_STATUS };
  handlers.clear();
  const group = teamIpcHandlers({
    host: fakeHost as any,
    localServers: null,
    ownerTransfers: {} as any,
    remoteDesktop: {} as any,
    remoteServers: manager,
    takePendingInvite: () => null,
  }).servers;
  for (const [name, bound] of Object.entries(group))
    (bound as (channel: string) => void)((IPC_ENDPOINTS.servers as any)[name].channel);
  return { scratch, events, progress, manager, levels };
}

type World = ReturnType<typeof world>;

/** One manager call, with the arguments of its TS callers. */
async function call(current: World, op: string, args: any[]): Promise<unknown> {
  const manager = current.manager;
  switch (op) {
    case "uploadAttachment":
      return runCauseEffect(manager.uploadAttachment(args[0], args[1], text(args[2]), args[3]));
    case "downloadAttachment": {
      const options = args[2] ?? {};
      return runCauseEffect(
        manager.downloadAttachment(args[0], args[1], options.preview ?? false, options.size, options.queued),
      );
    }
    case "downloadThenStop": {
      const download = runCauseEffect(manager.downloadAttachment(args[0], args[1], false, args[2]));
      await new Promise((done) => setTimeout(done, STOP_AFTER_MS));
      manager.stopAttachmentDownload(args[0], args[1]);
      return download;
    }
    case "downloadAttachmentPreview":
      return runCauseEffect(manager.downloadAttachmentPreview(args[0], args[1]));
    case "downloadAgentAvatar":
      return runCauseEffect(manager.downloadAgentAvatar(args[0], args[1], args[2] ?? undefined));
    case "downloadChannelImage":
      return runCauseEffect(manager.downloadChannelImage(args[0], args[1], args[2]));
    case "downloadServerLogo":
      return runCauseEffect(manager.downloadServerLogo(args[0], args[1]));
    case "forgetSavedPictures":
      await Effect.runPromise(manager.forgetSavedPictures());
      return null;
    case "forgetCachedAttachments":
      manager.forgetCachedAttachments(args[0]);
      return null;
    case "downloadSharedFile":
      return runCauseEffect(manager.downloadSharedFile(args[0], args[1], args[2] ?? undefined));
    case "downloadWorkspaceFile":
      return runCauseEffect(
        manager.downloadWorkspaceFile(args[0], args[1], args[2], args[3] ?? undefined, args[4] ?? false),
      );
    case "stageAgentImport":
      return runCauseEffect(manager.stageAgentImport(args[0], text(args[1])));
    case "stageAgentImportInParts": {
      const path = join(current.scratch, "export.zip");
      writeFileSync(path, args[1]);
      return runCauseEffect(manager.stageAgentImportInParts(args[0], path, args[2]));
    }
    case "stageInstanceTransfer":
      return runCauseEffect(manager.stageInstanceTransfer(args[0], text(args[1])));
    case "downloadInstanceTransfer":
      return runCauseEffect(manager.downloadInstanceTransfer(args[0], args[1]));
    case "sendInstanceTransferPart":
      return runCauseEffect(manager.sendInstanceTransferPart(args[0], args[1], text(args[2])));
    case "readInstanceTransferPart":
      return runCauseEffect(manager.readInstanceTransferPart(args[0], args[1]));
    case "setAgentNotificationLevel":
      return runCauseEffect(manager.setAgentNotificationLevel(args[0], args[1]));
    case "notificationLevels":
      return runCauseEffect(manager.notificationLevels(args[0]));
    default:
      throw new Error(`unknown op ${op}`);
  }
}

/** The saved picture files, relative to the remote pictures folder, sorted. */
function pictureFiles(root: string): string[] | null {
  if (!existsSync(root)) return null;
  const out: string[] = [];
  const walk = (folder: string, prefix: string) => {
    for (const name of readdirSync(folder)) {
      const path = join(folder, name);
      if (statSync(path).isDirectory()) walk(path, `${prefix}${name}/`);
      else out.push(`${prefix}${name}`);
    }
  };
  walk(root, "");
  return out.sort();
}

async function run(name: string, localLevels: boolean, steps: Step[]) {
  const current = world(localLevels);
  if (current.levels) await Effect.runPromise(current.levels.load());
  await Effect.runPromise(current.manager.initialize());
  const levelsFile = join(current.scratch, "levels.json");
  const out: Step[] = [];
  for (const step of steps) {
    requests.length = 0;
    current.events.length = 0;
    current.progress.length = 0;
    overrides = (step.host as typeof overrides | undefined) ?? {};
    let outcome: unknown;
    if (typeof step.channel === "string") {
      const payload = JSON.parse(JSON.stringify(step.payload).replaceAll("{invite}", INVITE));
      outcome = await invoke(step.channel, payload);
    } else {
      try {
        outcome = { result: wire(await call(current, step.op as string, step.args as any[]), current.scratch) };
      } catch (error) {
        outcome = { error: errorOf(error) };
      }
    }
    await settle();
    out.push({
      ...step,
      outcome,
      requests: wire(requests),
      events: wire(current.events),
      progress: current.progress.length ? current.progress[current.progress.length - 1] : null,
      levels: existsSync(levelsFile) ? JSON.parse(readFileSync(levelsFile, "utf8")) : null,
      pictures: pictureFiles(join(current.scratch, "remote-pictures")),
    });
  }
  await Effect.runPromise(current.manager.stop());
  rmSync(current.scratch, { recursive: true, force: true });
  return { name, steps: out };
}

const join_ = { channel: "servers:join", payload: { inviteUrl: "{invite}" } };
const op = (name: string, args: unknown[], host?: Record<string, Route>) => ({
  op: name,
  args,
  ...(host ? { host } : {}),
});
const INVITE = createInviteUrl(
  { apiUrl: `${API}/`, serverId: SERVER_ID, fingerprint: FINGERPRINT, token: INVITE_TOKEN },
  { allowLocalDevelopmentApiUrl: true },
);
const failed = (status: number, body: unknown): Route => ({ status, body });

const scenarios = [
  await run("files", false, [
    op("downloadAttachment", ["att-2", SERVER_ID]),
    join_,
    op("uploadAttachment", ["a bé.png", "image/png", "png-bytes", SERVER_ID]),
    op("downloadAttachment", ["att-1", SERVER_ID]),
    op("uploadAttachment", ["notes.txt", "", "notes", SERVER_ID]),
    op("downloadAttachment", ["att-4", SERVER_ID]),
    op("downloadAttachment", ["att-2", SERVER_ID]),
    op("downloadAttachment", ["att-2", SERVER_ID]),
    op("downloadAttachment", ["att-3", SERVER_ID, { size: 5 }]),
    op("downloadAttachment", ["att-3", SERVER_ID, { preview: true }]),
    op("downloadAttachment", ["missing", SERVER_ID]),
    op("downloadAttachment", ["att-2", "unknown-server"]),
    op("downloadThenStop", ["att slow", SERVER_ID, 10]),
    op("downloadAttachmentPreview", ["att-2", SERVER_ID]),
    op("downloadAttachmentPreview", ["att-2", SERVER_ID]),
    op("downloadAttachmentPreview", ["att-3", SERVER_ID]),
    op("downloadAttachmentPreview", ["att-5", SERVER_ID]),
    op("downloadAttachmentPreview", ["nope", SERVER_ID]),
    op("downloadAttachmentPreview", ["att-2", "unknown-server"]),
    op("forgetCachedAttachments", [SERVER_ID]),
    op("downloadAttachment", ["att-1", SERVER_ID]),
    op("downloadAttachment", ["att-2", SERVER_ID]),
    op("downloadAttachmentPreview", ["att-2", SERVER_ID]),
    op("uploadAttachment", ["a bé.png", "image/png", "png-bytes", SERVER_ID], {
      "POST /v1/attachments?name=a+b%C3%A9.png&mime=image%2Fpng": failed(500, { error: "Disk full." }),
    }),
    op("downloadAgentAvatar", ["a-1", SERVER_ID, "3"]),
    op("downloadAgentAvatar", ["a-1", SERVER_ID, "3"]),
    op("downloadAgentAvatar", ["a-1", SERVER_ID]),
    op("downloadAgentAvatar", ["a 2", SERVER_ID, "1"]),
    op("downloadAgentAvatar", ["a-1", "unknown-server", "3"]),
    op("downloadChannelImage", ["c-1", SERVER_ID, "7"]),
    op("downloadChannelImage", ["c-1", SERVER_ID, "7"]),
    op("downloadChannelImage", ["c-2", SERVER_ID, "1"]),
    op("downloadServerLogo", [SERVER_ID, LOGO_VERSION]),
    op("downloadServerLogo", [SERVER_ID, "old"]),
    op("forgetSavedPictures", []),
    op("downloadAgentAvatar", ["a-1", SERVER_ID, "3"]),
    op("downloadSharedFile", ["docs/a b.txt", SERVER_ID]),
    op("downloadSharedFile", ["docs/plain.md", SERVER_ID]),
    op("downloadSharedFile", ["docs/a b.txt", SERVER_ID, 4]),
    op("downloadSharedFile", ["docs/gone.txt", SERVER_ID]),
    op("downloadWorkspaceFile", ["a-1", "notes/ü.md", SERVER_ID, null, true]),
    op("downloadWorkspaceFile", ["a-1", "notes/b.md", SERVER_ID]),
    op("downloadWorkspaceFile", ["a-1", "notes/b.md", SERVER_ID], {
      "GET /v1/workspace-files?botId=a-1&path=notes%2Fb.md": failed(403, { error: "No access." }),
    }),
    op("stageAgentImport", [SERVER_ID, "zip-export"]),
    op("stageAgentImport", [SERVER_ID, "zip-export"], {
      "POST /v1/agent-import/stage": failed(500, { error: "Broken export." }),
    }),
    op("stageAgentImport", [SERVER_ID, "zip-export"], {
      "POST /v1/agent-import/stage": { status: 200, body: { token: "x" } },
    }),
    op("stageAgentImportInParts", [SERVER_ID, "0123456789", 10]),
    op("stageAgentImportInParts", [SERVER_ID, "0123456789", 12]),
    op("stageAgentImportInParts", [SERVER_ID, "0123456789", 10], {
      "POST /v1/agent-import/v2/open": failed(413, { error: "Too large." }),
    }),
    op("stageAgentImportInParts", [SERVER_ID, "0123456789", 10], {
      "POST /v1/agent-import/v2/open": { status: 200, body: { upload: "u-1" } },
    }),
    op("stageInstanceTransfer", [SERVER_ID, "transfer-zip"]),
    op("stageInstanceTransfer", [SERVER_ID, "transfer-zip"], {
      "POST /v1/instance-transfer/stage": failed(503, { error: "Broken transfer.", code: "host_unavailable" }),
    }),
    op("downloadInstanceTransfer", [SERVER_ID, { agentIds: ["a-1"], includeSettings: true }]),
    op("downloadInstanceTransfer", [SERVER_ID, { agentIds: [] }], {
      "POST /v1/instance-transfer/export": failed(409, { error: "Busy." }),
    }),
    op("sendInstanceTransferPart", [SERVER_ID, { uploadId: "up-1", index: 0, sha256: "abc" }, "data"]),
    op("sendInstanceTransferPart", [SERVER_ID, { uploadId: "up-1", index: 1, sha256: "def" }, "data"]),
    op("readInstanceTransferPart", [SERVER_ID, { exportId: "e-1", index: 2 }]),
    op("readInstanceTransferPart", [SERVER_ID, { exportId: "e-1", index: 3 }], {
      "POST /v1/instance-transfer-chunks/export/chunk": failed(404, { error: "Gone." }),
    }),
    op("stageInstanceTransfer", ["unknown-server", "transfer-zip"]),
    op("setAgentNotificationLevel", [SERVER_ID, { agentId: "a-1", level: "nothing" }]),
    op("setAgentNotificationLevel", [SERVER_ID, { agentId: "a-1", level: null }], {
      "POST /v1/agent-notification-levels/set": { status: 200, body: { server: "needs-me", agents: [] } },
    }),
    op("setAgentNotificationLevel", [SERVER_ID, { agentId: "a-1", level: "all" }], {
      "POST /v1/agent-notification-levels/set": {
        status: 200,
        body: { server: "needs-me", agents: [{ agentId: "a-1", level: "all" }] },
      },
    }),
    op("notificationLevels", [SERVER_ID]),
    op("setAgentNotificationLevel", ["local", { agentId: "a-1", level: "nothing" }]),
    op("setAgentNotificationLevel", ["unknown-server", { agentId: "a-1", level: "nothing" }]),
    // Last: an answer the protocol refuses puts the server in its protocol error state.
    op("setAgentNotificationLevel", [SERVER_ID, { agentId: "a-1", level: "all" }], {
      "POST /v1/agent-notification-levels/set": { status: 200, body: { server: "loud", agents: [] } },
    }),
    op("uploadAttachment", ["notes.txt", "", "notes", SERVER_ID], {
      "POST /v1/attachments?name=notes.txt&mime=application%2Foctet-stream": failed(500, {
        error: "Broken.",
        code: "internal",
      }),
    }),
    op("downloadSharedFile", ["docs/plain.md", SERVER_ID]),
  ]),
  await run("local-levels", true, [
    op("notificationLevels", ["local"]),
    op("setAgentNotificationLevel", ["local", { agentId: "a-1", level: "nothing" }]),
    op("setAgentNotificationLevel", ["local", { agentId: "a-2", level: "all" }]),
    op("setAgentNotificationLevel", ["local", { agentId: "a-1", level: "needs-me" }]),
    op("notificationLevels", ["local"]),
    op("setAgentNotificationLevel", ["local", { agentId: "a-1", level: null }]),
    op("setAgentNotificationLevel", ["local", { agentId: "a-9", level: null }]),
    { channel: "servers:set-notification-level", payload: { serverId: "local", level: "needs-me" } },
    op("notificationLevels", ["local"]),
  ]),
];

host.stop(true);
writeFileSync(
  join(fixtures, "servers_files.json"),
  `${JSON.stringify({ seedHex: SEED_HEX, logoVersion: LOGO_VERSION, publicKeyPem: PUBLIC_KEY_PEM, serverId: SERVER_ID, inviteToken: INVITE_TOKEN, routes: ROUTES, hostStatus: HOST_STATUS, scenarios }, null, 2)}\n`,
);
console.log("wrote servers_files.json");
process.exit(0);
