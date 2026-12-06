import assert from "node:assert/strict";
import { type ChildProcess, spawn } from "node:child_process";
import { mkdir, mkdtemp, open, rm, writeFile } from "node:fs/promises";
import { createServer, type IncomingMessage, type Server, type ServerResponse } from "node:http";
import { createServer as createTcpServer } from "node:net";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import type { AgentClient } from "../src/backend/agent-client";
import type { AgentCliInfo } from "../src/backend/cli";
import {
  checkOpenCodeServer,
  type OpenCodeServerConnection,
  resolveOpenCodeServerCli,
} from "../src/backend/opencode-remote-server";
import { type AppServerNotification, getArray, getString, isRecord } from "../src/backend/protocol";
import { requireProviderDriver } from "../src/backend/provider-drivers";
import { runTurn, startThread, stopClients } from "./provider-fakes/host";

const OUT = resolve(import.meta.dirname, "../.codebot-build/opencode-remote-server-e2e");
const NL = "\n";
const PASSWORD = "e2e-remote-secret-4471";
const MODEL = "spark/agent-model";
const TOOL_MARKER = "RUN-TOOL";
const SLOW_MARKER = "STAY-SLOW";
const REPLY = "Hello from the remote model.";
const LOST_LIMIT_MS = 30_000;

interface Report {
  passed: boolean;
  openCodeVersion?: string;
  checks: { [check: string]: string };
  chat?: { reply: string; approvals: string[]; toolOutput: boolean };
  serverKilled?: { error: string | null; status: string | null; elapsedMs: number };
  reconnect?: { reply: string; error: string | null };
  wrongPassword?: string;
  leakedPassword: boolean;
  error?: string;
}

const report: Report = { passed: false, checks: {}, leakedPassword: false };
const clients: AgentClient[] = [];
const seenText: string[] = [];
let serve: ChildProcess | null = null;
let model: Server | null = null;
let modelRequests = 0;
let slowSeen: (() => void) | null = null;

async function freePort(): Promise<number> {
  const probe = createTcpServer();
  await new Promise<void>((listening) => probe.listen(0, "127.0.0.1", listening));
  const address = probe.address();
  await new Promise<void>((closed) => probe.close(() => closed()));
  if (!address || typeof address === "string") throw new Error("The port probe has no port.");
  return address.port;
}

type Json = string | number | boolean | null | readonly Json[] | { readonly [key: string]: Json };

function chunk(delta: { readonly [key: string]: Json }, finish: string | null): string {
  const value = {
    id: "chatcmpl-remote",
    object: "chat.completion.chunk",
    created: 0,
    model: "agent-model",
    choices: [{ index: 0, delta, finish_reason: finish }],
  };
  return `data: ${JSON.stringify(value)}${NL}${NL}`;
}

async function readBody(request: IncomingMessage): Promise<string> {
  const parts: Buffer[] = [];
  for await (const part of request) parts.push(Buffer.from(part));
  return Buffer.concat(parts).toString("utf8");
}

function lastUserText(body: string): { user: string; toolResults: number } {
  const messages = getArray(body ? JSON.parse(body) : null, "messages");
  const users = messages.filter((message) => getString(message, "role") === "user");
  const last = users.at(-1);
  return {
    user: isRecord(last) ? JSON.stringify(last.content ?? "") : "",
    toolResults: messages.filter((message) => getString(message, "role") === "tool").length,
  };
}

async function startModel(): Promise<number> {
  let calls = 0;
  model = createServer((request: IncomingMessage, response: ServerResponse) => {
    void readBody(request).then((body) => {
      modelRequests += 1;
      const { user, toolResults } = lastUserText(body);
      response.writeHead(200, { "content-type": "text/event-stream", "cache-control": "no-cache" });
      if (user.includes(SLOW_MARKER)) {
        response.write(chunk({ role: "assistant", content: "Working" }, null));
        slowSeen?.();
        return;
      }
      if (user.includes(TOOL_MARKER) && toolResults === 0) {
        calls += 1;
        const call = {
          index: 0,
          id: `call-${calls}`,
          type: "function",
          function: {
            name: "shell",
            arguments: JSON.stringify({ command: "echo remote-tool-ran", description: "Say hi" }),
          },
        };
        response.write(chunk({ role: "assistant", tool_calls: [call] }, null));
        response.write(chunk({}, "tool_calls"));
      } else {
        response.write(chunk({ role: "assistant", content: REPLY }, null));
        response.write(chunk({}, "stop"));
      }
      response.end(`data: [DONE]${NL}${NL}`);
    });
  });
  const server = model;
  await new Promise<void>((listening) => server.listen(0, "127.0.0.1", listening));
  const address = server.address();
  if (!address || typeof address === "string") throw new Error("The fake model has no port.");
  return address.port;
}

function closeModel(): void {
  model?.close();
  model?.closeAllConnections();
}

async function waitForServer(url: string, child: ChildProcess): Promise<void> {
  const deadline = Date.now() + 90_000;
  while (Date.now() < deadline) {
    if (child.exitCode !== null) throw new Error(`opencode serve exited with code ${child.exitCode}.`);
    const check = await checkOpenCodeServer({ url, username: "opencode", password: PASSWORD }, 2_000);
    if (check.status === "connected") return;
    await new Promise((wait) => setTimeout(wait, 500));
  }
  throw new Error("opencode serve did not start in 90 s.");
}

async function startServe(
  executable: string,
  root: string,
  port: number,
  modelPort: number,
  workspace: string,
): Promise<ChildProcess> {
  const home = join(root, "home");
  const env: NodeJS.ProcessEnv = {
    PATH: process.env.PATH ?? "/usr/bin:/bin",
    HOME: home,
    XDG_CONFIG_HOME: join(home, "config"),
    XDG_DATA_HOME: join(home, "data"),
    XDG_STATE_HOME: join(home, "state"),
    XDG_CACHE_HOME: join(home, "cache"),
    OPENCODE_SERVER_PASSWORD: PASSWORD,
    OPENCODE_DISABLE_AUTOUPDATE: "1",
    OPENCODE_DISABLE_MODELS_FETCH: "1",
    OPENCODE_CONFIG_CONTENT: JSON.stringify({
      provider: {
        spark: {
          npm: "@ai-sdk/openai-compatible",
          options: { baseURL: `http://127.0.0.1:${modelPort}/v1`, apiKey: "x" },
          models: { "agent-model": { name: "Agent model" } },
        },
      },
      model: MODEL,
    }),
  };
  for (const folder of ["config", "data", "state", "cache"]) await mkdir(join(home, folder), { recursive: true });
  const log = await open(join(OUT, "serve.log"), "a");
  const child = spawn(executable, ["serve", "--hostname", "127.0.0.1", "--port", String(port)], {
    cwd: workspace,
    env,
    stdio: ["ignore", log.fd, log.fd],
  });
  child.once("exit", () => void log.close().catch(() => undefined));
  await waitForServer(`http://127.0.0.1:${port}`, child);
  return child;
}

async function stopServe(child: ChildProcess | null): Promise<void> {
  if (!child || child.exitCode !== null || child.signalCode !== null) return;
  const exited = new Promise<void>((done) => child.once("exit", () => done()));
  child.kill("SIGKILL");
  await exited;
}

function remoteClient(connection: OpenCodeServerConnection, cli: AgentCliInfo, root: string): AgentClient {
  const client = requireProviderDriver("opencode").createClient(cli, 60_000, {
    apiKey: () => null,
    customProviders: () => [],
    mcpServers: () => [],
    providerStateDirectory: join(root, "provider-state"),
    openCodeServer: () => connection,
  });
  client.on("notification", (notification: AppServerNotification) => {
    seenText.push(JSON.stringify(notification.params ?? null));
  });
  clients.push(client);
  return client;
}

function answerApprovals(client: AgentClient, approvals: string[]): void {
  client.on("request", (request) => {
    approvals.push(request.method);
    seenText.push(JSON.stringify(request.params ?? null));
    client.respond(request.id, { decision: "accept" });
  });
}

const root = await mkdtemp(join(tmpdir(), "codebot-opencode-remote-"));
const workspace = join(root, "workspace");

try {
  await rm(OUT, { recursive: true, force: true });
  await mkdir(OUT, { recursive: true });
  await mkdir(workspace, { recursive: true });
  const executable = process.env.OPENCODE_CLI ?? process.argv[2];
  if (!executable) throw new Error("Give the opencode binary in OPENCODE_CLI or as the first argument.");
  const modelPort = await startModel();
  const port = await freePort();
  const url = `http://127.0.0.1:${port}`;
  serve = await startServe(executable, root, port, modelPort, workspace);

  const connected = await checkOpenCodeServer({ url, username: "opencode", password: PASSWORD });
  report.checks.connected = connected.status;
  report.openCodeVersion = connected.version ?? "unknown";
  assert.equal(connected.status, "connected");
  const wrong = await checkOpenCodeServer({ url, username: "opencode", password: "not-the-password" });
  report.checks.wrongPassword = wrong.status;
  assert.equal(wrong.status, "unauthorized");
  const none = await checkOpenCodeServer({ url, username: "opencode", password: null });
  report.checks.noPassword = none.status;
  assert.equal(none.status, "unauthorized");
  const closed = await checkOpenCodeServer({
    url: `http://127.0.0.1:${await freePort()}`,
    username: "opencode",
    password: PASSWORD,
  });
  report.checks.wrongUrl = closed.status;
  assert.equal(closed.status, "unreachable");
  const notOpenCode = await checkOpenCodeServer({
    url: `http://127.0.0.1:${modelPort}`,
    username: "opencode",
    password: PASSWORD,
  });
  report.checks.notOpenCode = notOpenCode.status;
  assert.equal(notOpenCode.status, "not-opencode");
  report.checks.badScheme = (await checkOpenCodeServer({ url: "ftp://example", username: "", password: null })).status;
  assert.equal(report.checks.badScheme, "invalid-url");

  const wrongFailure = await resolveOpenCodeServerCli({
    url,
    username: "opencode",
    password: "not-the-password",
    folder: null,
  }).then(
    () => "resolved",
    (error: unknown) => (error instanceof Error ? error.message : String(error)),
  );
  report.wrongPassword = wrongFailure;
  assert.match(wrongFailure, /password/iu);
  assert.ok(!wrongFailure.includes("not-the-password"), "The error shows the password.");

  const connection: OpenCodeServerConnection = { url, username: "opencode", password: PASSWORD, folder: workspace };
  const cli = await resolveOpenCodeServerCli(connection);
  const approvals: string[] = [];
  const client = remoteClient(connection, cli, root);
  answerApprovals(client, approvals);
  client.start();
  const thread = await startThread(client, { cwd: workspace, model: MODEL });
  const chat = await runTurn(client, thread, { model: MODEL, text: `${TOOL_MARKER}: say hi.`, timeoutMs: 120_000 });
  assert.equal(chat.error, null, `The chat turn failed: ${chat.error}`);
  assert.match(chat.reply, /Hello from the remote model/u);
  const toolOutput = seenText.some((text) => text.includes("remote-tool-ran"));
  report.chat = { reply: chat.reply, approvals: [...approvals], toolOutput };
  assert.ok(
    approvals.some((method) => method.endsWith("/requestApproval")),
    "The shell tool asked for no approval.",
  );
  assert.ok(toolOutput, "The tool output did not arrive.");

  const slow = new Promise<void>((seen) => {
    slowSeen = seen;
  });
  const started = Date.now();
  const lost = runTurn(client, thread, { model: MODEL, text: `${SLOW_MARKER}: think.`, timeoutMs: 90_000 });
  await slow;
  const killedAt = Date.now();
  await stopServe(serve);
  serve = null;
  const lostTurn = await lost;
  const elapsedMs = Date.now() - killedAt;
  report.serverKilled = { error: lostTurn.error, status: lostTurn.status, elapsedMs };
  assert.ok(lostTurn.error !== null || lostTurn.status === "failed", "The turn did not fail after the server stopped.");
  assert.ok(elapsedMs < LOST_LIMIT_MS, `The turn took ${elapsedMs} ms to fail.`);
  assert.ok(Date.now() - started < 90_000);

  serve = await startServe(executable, root, port, modelPort, workspace);
  const again = await runTurn(client, thread, { model: MODEL, text: "Say hello again.", timeoutMs: 120_000 });
  report.reconnect = { reply: again.reply, error: again.error };
  assert.equal(again.error, null, `The turn after the restart failed: ${again.error}`);
  assert.match(again.reply, /Hello from the remote model/u);

  report.leakedPassword = seenText.some((text) => text.includes(PASSWORD));
  assert.equal(report.leakedPassword, false, "A notification shows the password.");
  report.passed = true;
} catch (error) {
  report.error = error instanceof Error ? (error.stack ?? error.message) : String(error);
  process.exitCode = 1;
} finally {
  await stopClients(clients);
  await stopServe(serve);
  closeModel();
  await rm(root, { recursive: true, force: true });
  await mkdir(OUT, { recursive: true });
  await writeFile(join(OUT, "report.json"), `${JSON.stringify(report, null, 2)}${NL}`);
  process.stdout.write(`${JSON.stringify({ passed: report.passed, error: report.error ?? null })}${NL}`);
  process.stdout.write(`Model requests: ${modelRequests}${NL}`);
}
