// Records the wire dialogue and outcome of the TypeScript ACP sign-in (startAcpAuthentication) against a
// scripted agent into tests/fixtures/acp-sign-in.cases.json, for acp_sign_in.rs.
// Run: bun crates/providers/tests/ts/record-acp-sign-in.ts
import { chmodSync, copyFileSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { Effect, Exit, Scope } from "effect";
import { startAcpAuthentication } from "../../../../src/backend/acp-sign-in";

const here = import.meta.dirname;
type Json = Record<string, unknown>;
const ok = (result: unknown = {}) => ({ result });
const fail = (message: string, data?: unknown) => ({ error: { code: -32603, message, ...(data === undefined ? {} : { data }) } });
const init = (methods: string[] = ["m1"], extra: Json = {}) => ok({ protocolVersion: 1, authMethods: methods.map((id) => ({ id, name: id })), agentCapabilities: extra });
const canLogOut = { auth: { logout: {} } };

interface Case {
  name: string;
  script: Json;
  options?: Json;
  timeoutMs?: number;
  opener?: "google" | "devin";
  delegated?: boolean;
}
const cases: Case[] = [
  { name: "login ok", script: { responses: { initialize: init(), authenticate: ok() } } },
  { name: "login with unlisted method", script: { responses: { initialize: init(["other"]) } } },
  { name: "login without method list", script: { responses: { initialize: ok({ protocolVersion: 1 }), authenticate: ok() } } },
  { name: "authenticate error with reason", script: { responses: { initialize: init(), authenticate: fail("Bad token: sk-1234", { details: "  account   suspended \n today " }) } } },
  { name: "authenticate error plain message", script: { responses: { initialize: init(), authenticate: fail("Denied") } } },
  { name: "authenticate error empty", script: { responses: { initialize: init(), authenticate: { error: { code: -32603, message: "" } } } } },
  { name: "authenticate long reason", script: { responses: { initialize: init(), authenticate: fail("x".repeat(260)) } } },
  { name: "network failure", script: { responses: { initialize: init(), authenticate: fail("dial tcp 1.2.3.4:443: connect: connection refused") } } },
  { name: "network failure dns", script: { responses: { initialize: init(), authenticate: fail("lookup auth.example.com on 10.0.0.1:53: no such host") } } },
  { name: "no browser", script: { responses: { initialize: init(), authenticate: fail("x", { details: "No browser is available here, sorry" }) } } },
  { name: "initialize error", script: { responses: { initialize: fail("Unsupported protocol") } } },
  { name: "logout then login", options: { logout: true }, script: { responses: { initialize: init(["m1"], canLogOut), logout: ok(), authenticate: ok() } } },
  { name: "logout without capability logs in", options: { logout: true }, script: { responses: { initialize: init(), authenticate: ok() } } },
  { name: "logout only", options: { logoutOnly: true }, script: { responses: { initialize: init(["zzz"], canLogOut), logout: ok() } } },
  { name: "logout only no capability", options: { logoutOnly: true }, script: { responses: { initialize: init() } } },
  { name: "logout only extension method", options: { logoutOnly: true, signOutMethod: "_vendor/signOut" }, script: { responses: { initialize: init(), "_vendor/signOut": ok() } } },
  { name: "logout only error with reason", options: { logoutOnly: true }, script: { responses: { initialize: init(["m1"], canLogOut), logout: fail("x", { details: "Server said no" }) } } },
  { name: "logout only error without reason", options: { logoutOnly: true }, script: { responses: { initialize: init(["m1"], canLogOut), logout: { error: { code: -32603, message: "" } } } } },
  { name: "delegated sign in", delegated: true, script: { responses: { initialize: init(), authenticate: [ok({ _meta: { m1: { signInUrl: "https://login.example.com/a?x=1", attemptId: "att-1" } } }), ok({ _meta: { m1: { status: "completed" } } })] } } },
  { name: "delegated no link", delegated: true, script: { responses: { initialize: init(), authenticate: ok({ _meta: { m1: { signInUrl: "http://login.example.com/", attemptId: "att-1" } } }) } } },
  { name: "delegated link with password", delegated: true, script: { responses: { initialize: init(), authenticate: ok({ _meta: { m1: { signInUrl: "https://u:p@login.example.com/", attemptId: "att-1" } } }) } } },
  { name: "delegated no attempt id", delegated: true, script: { responses: { initialize: init(), authenticate: ok({ _meta: { m1: { signInUrl: "https://login.example.com/" } } }) } } },
  { name: "delegated not completed", delegated: true, script: { responses: { initialize: init(), authenticate: [ok({ _meta: { m1: { signInUrl: "https://login.example.com/", attemptId: "a" } } }), ok({ _meta: { m1: { status: "pending" } } })] } } },
  { name: "agent asks first", script: { firstRequest: true, responses: { initialize: init(), authenticate: ok() } } },
  { name: "agent exits", script: { exitAfter: "initialize", silent: [], responses: { initialize: init(["m1"]) }, silentAuth: true } as Json },
  { name: "no start timeout", timeoutMs: 400, script: { silent: ["initialize"] } },
  { name: "timeout after start", timeoutMs: 600, script: { silent: ["authenticate"], responses: { initialize: init() } } },
  { name: "google page opened", opener: "google", script: { delayMs: 700, openOn: { method: "authenticate", url: "https://accounts.google.com/o/oauth2/v2/auth?client_id=1&scope=a%20b" }, responses: { initialize: init(), authenticate: ok() } } },
  { name: "google page with prompt", opener: "google", script: { delayMs: 700, openOn: { method: "authenticate", url: "https://accounts.google.com/o/oauth2/auth?prompt=consent&x=1&prompt=login" }, responses: { initialize: init(), authenticate: ok() } } },
  { name: "google page with none prompt", opener: "google", script: { delayMs: 700, openOn: { method: "authenticate", url: "https://accounts.google.com/o/oauth2/auth?prompt=none" }, responses: { initialize: init(), authenticate: ok() } } },
  { name: "google page wrong site", opener: "google", script: { openOn: { method: "authenticate", url: "https://evil.example.com/o/oauth2/auth" }, silent: ["authenticate"], responses: { initialize: init() } }, timeoutMs: 1500 },
  { name: "devin page opened", opener: "devin", script: { delayMs: 700, openOn: { method: "authenticate", url: "https://APP.devin.ai/login?a=1 2" }, responses: { initialize: init(), authenticate: ok() } } },
  { name: "devin page wrong site", opener: "devin", script: { openOn: { method: "authenticate", url: "https://app.devin.ai.evil.com/x" }, silent: ["authenticate"], responses: { initialize: init() } }, timeoutMs: 1500 },
];

const dir = mkdtempSync(join(tmpdir(), "rec-acp-signin-"));
const agent = join(dir, "agent.cjs");
copyFileSync(join(here, "scripted-auth-agent.cjs"), agent);
chmodSync(agent, 0o755);
const out: Json[] = [];
for (const c of cases) {
  const script = join(dir, "script.json");
  const logPath = join(dir, "wire.jsonl");
  writeFileSync(logPath, "");
  const scriptJson = { ...c.script } as Json;
  if (scriptJson.silentAuth) {
    scriptJson.silent = ["authenticate"];
    delete scriptJson.silentAuth;
  }
  writeFileSync(script, JSON.stringify(scriptJson));
  const opened: string[] = [];
  const urls: string[] = [];
  const scope = Effect.runSync(Scope.make());
  const result = await Effect.runPromiseExit(
    Effect.gen(function* () {
      const started = yield* startAcpAuthentication({
        executable: agent,
        argv: [],
        env: { AUTH_SCRIPT: script, AUTH_LOG: logPath },
        methodId: "m1",
        timeoutMs: c.timeoutMs ?? 10_000,
        ...(c.options ?? {}),
        ...(c.delegated ? { onSignInUrl: (url: string) => urls.push(url) } : {}),
        ...(c.opener ? { openSignInPage: { site: c.opener, open: async (url: string) => void opened.push(url) } } : {}),
      } as never);
      yield* started.done;
    }).pipe(Scope.provide(scope)),
  );
  await Effect.runPromise(Scope.close(scope, Exit.void));
  const message = Exit.isSuccess(result) ? null : (() => {
    const cause = JSON.stringify(result.cause);
    const found = /"message":"((?:[^"\\]|\\.)*)"/.exec(cause);
    return found ? JSON.parse(`"${found[1]}"`) : cause;
  })();
  const wire = readFileSync(logPath, "utf8").split("\n").filter(Boolean).map((l) => JSON.parse(l));
  out.push({
    name: c.name, script: c.script, options: c.options ?? {}, delegated: c.delegated ?? false, opener: c.opener ?? null, timeoutMs: c.timeoutMs ?? null,
    wire, ok: Exit.isSuccess(result), message, opened, urls, platform: process.platform,
  });
  console.log(c.name, "->", Exit.isSuccess(result) ? "ok" : message);
}
rmSync(dir, { recursive: true, force: true });
writeFileSync(resolve(here, "../fixtures/acp-sign-in.cases.json"), `${JSON.stringify(out, null, 1)}\n`);
