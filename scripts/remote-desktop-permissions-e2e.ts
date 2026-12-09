import assert from "node:assert/strict";
import { mkdir, mkdtemp, writeFile } from "node:fs/promises";
import { createServer, type Server } from "node:http";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { DEFAULT_REMOTE_VIEWER_PERMISSIONS, type RemoteViewerPermissions } from "@codebot/contracts/ipc";
import { createCodeBotLogger } from "@codebot/logging";
import { Effect } from "effect";
import { runCauseEffect } from "../src/backend/effect-boundary";
import {
  powerCommandCandidates,
  type RemotePowerAction,
  type RemotePowerCommand,
  type RemotePowerResult,
  runRemotePowerAction,
} from "../src/main/remote-desktop-power";
import type { RemoteDesktopRuntimePaths } from "../src/main/remote-desktop-runtime-artifact";
import { type RemoteScreenAuditEvent, RemoteScreenGateway } from "../src/main/remote-screen-gateway";

const logger = createCodeBotLogger("remote-desktop-permissions-e2e");
const ROOT = resolve(import.meta.dirname, "..");
const OUT = resolve(ROOT, ".codebot-build/remote-desktop-permissions-e2e");
const UNUSED_PATHS: RemoteDesktopRuntimePaths = {
  sunshine: "/nonexistent/sunshine",
  moonlightWebServer: "/nonexistent/web-server",
  moonlightStreamer: "/nonexistent/streamer",
};
const DISPLAY = { id: "1", label: "Primary display", width: 1920, height: 1080, primary: true };

function listen(server: Server): Promise<number> {
  return new Promise((resolveListen) =>
    server.listen(0, "127.0.0.1", () => {
      const address = server.address();
      resolveListen(typeof address === "object" && address !== null ? address.port : 0);
    }),
  );
}

const moonlight = createServer((_request, response) => {
  response.writeHead(404);
  response.end();
});
const moonlightPort = await listen(moonlight);
let hostPermissions: RemoteViewerPermissions = { ...DEFAULT_REMOTE_VIEWER_PERMISSIONS };
let hostClipboard = "";
let powerResult: RemotePowerResult = "done";
const powerCalls: RemotePowerAction[] = [];
const audits: RemoteScreenAuditEvent[] = [];
const gateway = new RemoteScreenGateway({
  platform: "linux",
  sessionEnvironment: { DISPLAY: ":0" },
  unattended: false,
  runtimePaths: UNUSED_PATHS,
  runtimeStateDirectory: await mkdtemp(join(tmpdir(), "codebot-remote-permissions-e2e-")),
  getRuntimeCredentials: () => Effect.succeed({ username: "codebot-e2e", password: "codebot-local-e2e-only" }),
  getDisplays: () => [DISPLAY],
  getIceServers: () => Effect.succeed([]),
  readClipboard: async () => hostClipboard,
  writeClipboard: async (text) => {
    hostClipboard = text;
  },
  getViewerPermissions: () => hostPermissions,
  runPowerAction: async (action) => {
    powerCalls.push(action);
    return powerResult;
  },
  audit: (event) => audits.push(event),
  createRuntime: () => ({
    start: () =>
      Effect.succeed({
        authHeader: "x-codebot-e2e",
        baseUrl: `http://127.0.0.1:${moonlightPort}`,
        hostId: 1,
        hostIds: [1, 2, 3, 4],
        desktopAppId: 1,
        displays: [DISPLAY],
        selectedDisplayId: DISPLAY.id,
      }),
    selectDisplay: () => Effect.void,
    stop: () => Effect.void,
  }),
});
const host = createServer((request, response) => {
  const url = new URL(request.url ?? "/", "http://127.0.0.1");
  if (!gateway.handlesHttp(url)) {
    response.writeHead(404);
    response.end();
    return;
  }
  void runCauseEffect(gateway.handleHttp(request, response, url));
});
const hostOrigin = `http://127.0.0.1:${await listen(host)}`;

async function open(permissions?: Partial<RemoteViewerPermissions>) {
  const session = await runCauseEffect(
    gateway.createSession({
      serverId: "remote-permissions-e2e",
      memberId: "remote-permissions-e2e-member",
      teamSessionId: `team-session-${crypto.randomUUID()}`,
      teamSessionExpiresAt: new Date(Date.now() + 86_400_000).toISOString(),
      publicHttpBaseUrl: hostOrigin,
      ...(permissions ? { permissions } : {}),
    }),
  );
  const base = `${hostOrigin}/v1/remote-screen/sessions/${session.id}`;
  const authorized = await fetch(`${base}/authorize`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ grant: session.viewerGrant }),
  });
  assert.equal(authorized.status, 204);
  const cookie = (authorized.headers.get("set-cookie") ?? "").split(";")[0] ?? "";
  const call = (path: string, init: RequestInit = {}) =>
    fetch(`${base}/moonlight/${path}`, { ...init, headers: { cookie, ...init.headers } });
  const power = (action: string) =>
    call("codebot-power", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ action }),
    });
  const paste = (text: string) => call("codebot-clipboard", { method: "POST", body: text });
  return { session, call, power, paste };
}

const report: { defaults?: object; power?: object; viewOnly?: object; perSession?: string; commands?: object } = {};
try {
  const viewer = await open();
  const defaults = {
    clipboard: (await viewer.paste("hello")).status,
    power: (await viewer.power("lock")).status,
    file: (await viewer.call("codebot-files/config")).status,
  };
  report.defaults = defaults;
  assert.equal(hostClipboard, "hello");
  assert.equal(defaults.clipboard, 204);
  assert.equal(defaults.power, 403);
  assert.notEqual(defaults.file, 403, "File transfer stays reachable by default.");
  assert.equal(powerCalls.length, 0, "A denied power action must not run.");

  hostPermissions = { ...hostPermissions, powerActions: true };
  assert.equal((await viewer.power("lock")).status, 204);
  assert.equal((await viewer.power("restart")).status, 204);
  assert.equal((await viewer.power("shutdown")).status, 400);
  assert.deepEqual(powerCalls, ["lock", "restart"]);
  const powerAudits = audits.filter((event) => event.event === "power");
  assert.deepEqual(
    powerAudits.map((event) => event.reason),
    ["lock", "restart"],
  );
  assert.ok(
    powerAudits.every((event) => !JSON.stringify(event).includes("hello")),
    "The audit holds no contents.",
  );
  powerResult = "unavailable";
  assert.equal((await viewer.power("lock")).status, 501);
  powerResult = "done";
  const crossSite = await viewer.call("codebot-power", {
    method: "POST",
    headers: { "Content-Type": "application/json", "sec-fetch-site": "cross-site" },
    body: JSON.stringify({ action: "lock" }),
  });
  assert.equal(crossSite.status, 403);
  report.power = { audits: powerAudits.map((event) => event.reason), calls: powerCalls };

  const script = await (await viewer.call("codebot-paste.js")).text();
  assert.match(script, /"powerActions":true/);
  assert.match(script, /codebot-clipboard/);

  hostPermissions = { ...hostPermissions, control: false };
  const viewOnlyStatuses = {
    clipboardPaste: (await viewer.paste("blocked")).status,
    clipboardCopy: (await viewer.call("codebot-clipboard")).status,
    power: (await viewer.power("lock")).status,
    files: (await viewer.call("codebot-files/config")).status,
  };
  assert.deepEqual(viewOnlyStatuses, { clipboardPaste: 403, clipboardCopy: 403, power: 403, files: 403 });
  assert.equal(hostClipboard, "hello", "A view-only paste must not reach the host clipboard.");
  const viewOnlyScript = await (await viewer.call("codebot-paste.js")).text();
  assert.match(viewOnlyScript, /"control":false/);
  assert.doesNotMatch(viewOnlyScript, /COPY_SESSION/);
  assert.equal(gateway.viewerPermits(viewer.session.id, "clipboard"), false);
  report.viewOnly = viewOnlyStatuses;

  hostPermissions = { ...DEFAULT_REMOTE_VIEWER_PERMISSIONS, clipboard: false };
  assert.equal((await viewer.paste("blocked")).status, 403);
  assert.equal(gateway.viewerPermits(viewer.session.id, "control"), true);

  hostPermissions = { ...DEFAULT_REMOTE_VIEWER_PERMISSIONS, powerActions: true };
  const limited = await open({ control: false });
  assert.equal((await limited.power("lock")).status, 403, "A per-session view-only mask wins over the host setting.");
  assert.equal((await limited.paste("blocked")).status, 403);
  report.perSession = "view-only session refused power and clipboard";

  const run = async (platform: "darwin" | "win32" | "linux", action: RemotePowerAction, failing: number) => {
    const tried: RemotePowerCommand[] = [];
    let attempts = 0;
    const result = await runRemotePowerAction(action, {
      platform,
      exists: () => true,
      run: async (command) => {
        tried.push(command);
        attempts += 1;
        return attempts > failing;
      },
    });
    return { result, tried: tried.map((command) => command.file) };
  };
  const matrix = {
    darwinLock: await run("darwin", "lock", 0),
    darwinLockFallback: await run("darwin", "lock", 1),
    darwinRestart: await run("darwin", "restart", 0),
    windowsLock: await run("win32", "lock", 0),
    windowsRestart: await run("win32", "restart", 0),
    linuxLockFallback: await run("linux", "lock", 1),
    linuxRestartNone: await run("linux", "restart", 2),
  };
  assert.deepEqual(matrix.darwinLockFallback.tried.length, 2);
  assert.equal(matrix.windowsLock.tried[0], "rundll32.exe");
  assert.equal(matrix.linuxLockFallback.result, "done");
  assert.equal(matrix.linuxRestartNone.result, "unavailable");
  assert.equal(powerCommandCandidates("darwin", "lock", () => false).length, 1, "No CGSession file means pmset only.");
  report.commands = matrix;
} finally {
  await mkdir(OUT, { recursive: true });
  await writeFile(join(OUT, "report.json"), `${JSON.stringify(report, null, 2)}\n`);
  host.close();
  moonlight.close();
  await runCauseEffect(gateway.stop());
}
logger.info(`remote desktop permissions e2e passed; report in ${OUT}/report.json`);
process.exit(0);
