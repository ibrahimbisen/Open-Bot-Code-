// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: test doubles and parsed fixtures: the stubs hold only the members the test reads.
import { chmodSync, existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { Effect } from "effect";
import { afterAll, beforeAll, describe, expect, it, vi } from "vitest";
import { CodexLoginFlow, type CodexLoginHost } from "../../backend/agent/codex-login";
import type { AgentClient } from "../../backend/agent-client";
import { CodexAppServerClient } from "../../backend/app-server-client";
import type { CodexCliInfo } from "../../backend/cli";
import { decodeAccountLoginCompletedResult } from "../../backend/protocol";
import { RustCodexClient, RustProviderHost, resolveProviderHostBinary } from "./providers";

const resolved = vi.hoisted(() => ({ cli: { executable: "", version: "0.160.1", source: "managed" } }));

vi.mock("../../backend/cli", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../backend/cli")>();
  const { Effect: Effects } = await import("effect");
  return { ...actual, resolveInstalledFirst: () => Effects.succeed(resolved.cli) };
});

const FAKE_LOGIN_SERVER = `#!/usr/bin/env node
const fs = require("node:fs");
const { createInterface } = require("node:readline");
let account = null;
const write = (message) => process.stdout.write(JSON.stringify(message) + "\\n");
createInterface({ input: process.stdin }).on("line", (line) => {
  const message = JSON.parse(line);
  fs.appendFileSync(process.env.FAKE_LOGIN_LOG, JSON.stringify({ method: message.method, params: message.params ?? null }) + "\\n");
  if (message.id === undefined) return;
  const params = message.params || {};
  switch (message.method) {
    case "initialize":
      return write({ id: message.id, result: { userAgent: "fake-codex/0.160.1" } });
    case "account/read":
      return write({ id: message.id, result: { account, requiresOpenaiAuth: true } });
    case "account/login/start":
      if (params.type === "apiKey") {
        account = { type: "apiKey" };
        return write({ id: message.id, result: { type: "apiKey" } });
      }
      if (params.type === "chatgptDeviceCode")
        return write({ id: message.id, result: { type: "chatgptDeviceCode", loginId: "device-1", verificationUrl: "https://auth.example.com/device", userCode: "ABCD-1234" } });
      if (params.type === "chatgpt") {
        write({ id: message.id, result: { type: "chatgpt", loginId: "browser-1", authUrl: "https://auth.example.com/login?state=1" } });
        setTimeout(() => {
          account = { type: "chatgpt", email: "user@example.com", planType: "plus" };
          write({ method: "account/login/completed", params: { loginId: "browser-1", success: true, error: null } });
        }, 500);
        return;
      }
      return write({ id: message.id, error: { code: -32602, message: "unknown login type" } });
    case "account/login/cancel":
      return write({ id: message.id, result: { status: "canceled" } });
    default:
      return write({ id: message.id, error: { code: -32601, message: "unknown method " + message.method } });
  }
});
`;

type Kind = "ts" | "rust";

interface Outcome {
  readonly wire: unknown[];
  readonly result: unknown;
  readonly activated: unknown[];
  readonly failures: string[];
  readonly connection: string[];
  readonly opened: string[];
}

const binary = resolveProviderHostBinary();

describe.skipIf(process.platform === "win32" || !existsSync(binary))("Codex sign-in through the Rust host", () => {
  let folder = "";
  let server = "";
  let host: RustProviderHost;
  let run = 0;

  beforeAll(() => {
    folder = mkdtempSync(join(tmpdir(), "codex-login-"));
    server = join(folder, "fake-codex");
    writeFileSync(server, FAKE_LOGIN_SERVER);
    chmodSync(server, 0o755);
    resolved.cli = { executable: server, version: "0.160.1", source: "managed" };
    host = new RustProviderHost(process.env, binary);
  });

  afterAll(async () => {
    await host.shutdown();
    rmSync(folder, { recursive: true, force: true });
  });

  async function signIn(
    kind: Kind,
    scenario: (flow: CodexLoginFlow, opened: string[]) => Promise<unknown>,
  ): Promise<Outcome> {
    run += 1;
    const log = join(folder, `wire-${kind}-${run}.jsonl`);
    writeFileSync(log, "");
    const activated: unknown[] = [];
    const failures: string[] = [];
    const connection: string[] = [];
    const opened: string[] = [];
    const clients: AgentClient[] = [];
    let flow: CodexLoginFlow | undefined;
    const loginHost: CodexLoginHost = {
      bundledExecutable: () => server,
      installedChosen: () => false,
      createClient: (cli: CodexCliInfo) => {
        const env = { FAKE_LOGIN_LOG: log, PATH: process.env.PATH ?? "" };
        const client: AgentClient =
          kind === "rust"
            ? (new RustCodexClient(host, {
                executable: cli.executable,
                env,
                requestTimeoutMs: 5_000,
              }) as unknown as AgentClient)
            : new CodexAppServerClient(cli.executable, 5_000, env);
        client.on("notification", (notification) => {
          if (notification.method !== "account/login/completed" || !flow) return;
          void Effect.runPromise(flow.complete(decodeAccountLoginCompletedResult(notification.params), client));
        });
        clients.push(client);
        return client;
      },
      hasActiveClient: () => false,
      activate: (_client, _cli, account) => Effect.sync(() => void activated.push(account)),
      setConnecting: () => void connection.push("connecting"),
      isConnecting: () => false,
      clearConnectionState: () => void connection.push("cleared"),
      setFailure: (error) => void failures.push(String(error)),
    };
    flow = new CodexLoginFlow(loginHost);
    try {
      const result = await scenario(flow, opened);
      const wire = readFileSync(log, "utf8")
        .split("\n")
        .filter((line) => line.length > 0)
        .map((line) => JSON.parse(line) as unknown);
      return { wire, result, activated, failures, connection, opened };
    } finally {
      for (const client of clients) await Effect.runPromise(Effect.ignore(client.stop()));
    }
  }

  async function same(scenario: (flow: CodexLoginFlow, opened: string[]) => Promise<unknown>): Promise<Outcome> {
    const ts = await signIn("ts", scenario);
    const rust = await signIn("rust", scenario);
    expect(rust).toEqual(ts);
    return ts;
  }

  it("saves an API key like the TS client", async () => {
    const outcome = await same(async (flow) => {
      await Effect.runPromise(flow.saveApiKey("sk-test-123"));
      return "saved";
    });
    expect(outcome.wire.map((entry) => (entry as { method: string }).method)).toEqual([
      "initialize",
      "initialized",
      "account/login/start",
      "account/read",
    ]);
  });

  it("starts and cancels a device code sign-in like the TS client", async () => {
    const outcome = await same(async (flow) => {
      const started = await Effect.runPromise(flow.startDevice());
      const pending = flow.pending;
      await Effect.runPromise(flow.cancel(null));
      return {
        ...started,
        expiresAt: typeof (started as { expiresAt?: unknown }).expiresAt,
        pending,
        after: flow.pending,
      };
    });
    expect(outcome.result).toEqual({
      kind: "code",
      userCode: "ABCD-1234",
      verificationUrl: "https://auth.example.com/device",
      expiresAt: "number",
      pending: true,
      after: false,
    });
    expect(outcome.wire.at(-1)).toEqual({ method: "account/login/cancel", params: { loginId: "device-1" } });
    expect(outcome.connection).toEqual(["connecting", "cleared"]);
  });

  it("completes a browser sign-in from the server notification like the TS client", async () => {
    const outcome = await same(async (flow, opened) => {
      await Effect.runPromise(flow.startBrowser(async (url) => void opened.push(url)));
      return await Effect.runPromise(flow.settled());
    });
    expect(outcome.result).toBe(true);
    expect(outcome.opened).toEqual(["https://auth.example.com/login?state=1"]);
    expect(outcome.activated).toEqual([{ type: "chatgpt", email: "user@example.com", planType: "plus" }]);
    expect(outcome.wire.map((entry) => (entry as { method: string }).method)).toEqual([
      "initialize",
      "initialized",
      "account/read",
      "account/login/start",
      "account/read",
    ]);
  });
});
