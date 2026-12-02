import assert from "node:assert/strict";
import { mkdirSync, writeFileSync } from "node:fs";
import { mkdtemp, readFile, rm } from "node:fs/promises";
import { createServer, type IncomingMessage } from "node:http";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import type { CloudSyncStatus } from "@codebot/contracts/ipc";
import { sourceText } from "@codebot/i18n/source";
import { Effect } from "effect";
import { runCauseEffect } from "../src/backend/effect-boundary";
import { CloudSyncService } from "../src/main/cloud-sync-service";
import { CloudSyncStore } from "../src/main/cloud-sync-store";

const OUT = resolve(import.meta.dirname, "../.codebot-build/cloud-sync-login-e2e");
const PASSWORD = "e2e-app-password-5f1c";
const KEY = 0x5a;
const cipher = {
  encrypt: (value: string) => Buffer.from(Buffer.from(value, "utf8").map((byte) => byte ^ KEY)),
  decrypt: (value: Buffer) => Buffer.from(value.map((byte) => byte ^ KEY)).toString("utf8"),
  canPersist: () => true,
};
const report: { checks: string[]; passed: boolean; failure?: string } = { checks: [], passed: false };
const check = (name: string, ok: boolean) => {
  assert.ok(ok, name);
  report.checks.push(name);
};

interface ServerState {
  approved: boolean;
  accepts: boolean;
  revoked: number;
  foreignPoll: boolean;
  redirect: boolean;
  authorized: number;
  onAuthorized: (() => void) | null;
}
const server: ServerState = {
  approved: false,
  accepts: true,
  revoked: 0,
  foreignPoll: false,
  redirect: false,
  authorized: 0,
  onAuthorized: null,
};
const expected = `Basic ${Buffer.from(`alex:${PASSWORD}`).toString("base64")}`;

async function bodyOf(request: IncomingMessage): Promise<string> {
  let text = "";
  for await (const chunk of request) text += String(chunk);
  return text;
}

const http = createServer((request, response) => {
  void (async () => {
    const origin = `http://${request.headers.host}`;
    const path = request.url ?? "";
    const body = await bodyOf(request);
    const send = (status: number, value: unknown) => {
      response.writeHead(status, { "Content-Type": "application/json" });
      response.end(JSON.stringify(value));
    };
    if (path === "/index.php/login/v2" && request.method === "POST") {
      const poll = server.foreignPoll ? "https://attacker.example/poll" : `${origin}/poll`;
      return send(200, { login: `${origin}/flow`, poll: { endpoint: poll, token: "e2e-token" } });
    }
    if (path === "/poll") {
      if (!server.approved || body !== "token=e2e-token") return send(404, []);
      return send(200, { server: origin, loginName: "alex", appPassword: PASSWORD });
    }
    if (path.startsWith("/ocs/v2.php/cloud/user")) {
      if (server.redirect) {
        response.writeHead(302, { Location: "/elsewhere" });
        return response.end();
      }
      if (request.headers.authorization !== expected || !server.accepts) return send(401, {});
      server.authorized += 1;
      server.onAuthorized?.();
      return send(200, { ocs: { data: { id: "alex-id" } } });
    }
    if (path === "/ocs/v2.php/core/apppassword" && request.method === "DELETE") {
      server.revoked += 1;
      return send(200, {});
    }
    return send(500, {});
  })();
});

const folder = await mkdtemp(join(tmpdir(), "codebot-cloud-sync-"));
const path = join(folder, "cloud-sync.json");
const opened: string[] = [];
const services: CloudSyncService[] = [];
async function start(): Promise<CloudSyncService> {
  const service = new CloudSyncService({
    store: new CloudSyncStore(path, cipher),
    fetch: (url, init) => fetch(url, init),
    openExternal: async (url) => {
      opened.push(url);
    },
  });
  services.push(service);
  await Effect.runPromise(service.load());
  return service;
}
function reached(service: CloudSyncService, done: (status: CloudSyncStatus) => boolean): Promise<CloudSyncStatus> {
  if (done(service.status())) return Promise.resolve(service.status());
  return new Promise((settle, fail) => {
    const timer = setTimeout(() => fail(new Error(`Timed out: ${JSON.stringify(service.status())}`)), 15_000);
    const stop = service.onChanged((status) => {
      if (!done(status)) return;
      clearTimeout(timer);
      stop();
      settle(status);
    });
  });
}

try {
  await new Promise<void>((ready) => http.listen(0, "127.0.0.1", ready));
  const address = http.address();
  assert.ok(address && typeof address === "object");
  const serverUrl = `http://127.0.0.1:${address.port}`;
  const service = await start();
  check("starts signed out", service.status().state === "signed-out");
  for (const bad of ["http://cloud.example.com", "https://user:pw@cloud.example.com", "not a url"])
    await assert.rejects(runCauseEffect(service.connect({ serverUrl: bad })), {
      message: sourceText("error.cloudSync.addressInvalid"),
    });
  check("refuses plain http and addresses with credentials", opened.length === 0);

  server.foreignPoll = true;
  await runCauseEffect(service.connect({ serverUrl }));
  check("refuses a poll address on another host", service.status().state === "signed-out" && opened.length === 0);
  server.foreignPoll = false;

  await runCauseEffect(service.connect({ serverUrl }));
  check("waits for the browser", service.status().state === "pending");
  check("cancel ends the sign-in", service.cancel().state === "signed-out");

  server.approved = true;
  await runCauseEffect(service.connect({ serverUrl: `${serverUrl}/` }));
  const signedIn = await reached(service, (status) => status.state !== "pending");
  check("signs in after approval", signedIn.state === "signed-in" && signedIn.account === "alex");
  check("opens the server's sign-in page", opened.at(-1) === `${serverUrl}/flow`);
  check("status has no password", !JSON.stringify(signedIn).includes(PASSWORD));
  check("file has no readable password", !(await readFile(path, "utf8")).includes(PASSWORD));

  const restarted = await start();
  check("restart keeps the sign-in", restarted.status().state === "signed-in");

  server.accepts = false;
  const expired = await start();
  check(
    "a refused password shows as expired",
    (await reached(expired, (s) => s.state === "expired")).account === "alex",
  );
  server.accepts = true;

  const out = await runCauseEffect(restarted.disconnect());
  check("sign-out clears the account", out.state === "signed-out" && out.account === null && out.error === null);
  check("sign-out revokes the app password", server.revoked === 1);
  check("sign-out survives a restart", (await start()).status().state === "signed-out");

  const revokedBefore = server.revoked;
  const canceled = await start();
  const authorizedBefore = server.authorized;
  server.onAuthorized = () => {
    server.onAuthorized = null;
    canceled.cancel();
  };
  await runCauseEffect(canceled.connect({ serverUrl }));
  const deadline = Date.now() + 15_000;
  while (server.revoked === revokedBefore && Date.now() < deadline) await new Promise((next) => setTimeout(next, 20));
  check("cancel after approval was exercised", server.authorized === authorizedBefore + 1);
  check("cancel after approval stays signed out", canceled.status().state === "signed-out");
  check("cancel after approval revokes the unused password", server.revoked === revokedBefore + 1);
  check("cancel after approval saves nothing", (await start()).status().state === "signed-out");

  server.redirect = true;
  await runCauseEffect(restarted.connect({ serverUrl }));
  const redirected = await reached(restarted, (status) => status.state !== "pending");
  check("never follows a redirect with the password", redirected.state === "signed-out" && redirected.error !== null);
  report.passed = true;
} catch (error) {
  report.failure = error instanceof Error ? error.message : String(error);
  process.exitCode = 1;
} finally {
  for (const service of services) await Effect.runPromise(service.dispose());
  http.closeAllConnections();
  http.close();
  await rm(folder, { recursive: true, force: true });
  mkdirSync(OUT, { recursive: true });
  writeFileSync(join(OUT, "report.json"), `${JSON.stringify(report, null, 2)}\n`);
  process.stdout.write(`${JSON.stringify(report, null, 2)}\n`);
}
