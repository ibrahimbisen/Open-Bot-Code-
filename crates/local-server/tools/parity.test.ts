// biome-ignore-all lint: parity test, run by hand.
// The desktop app's real `LocalServers` (src/main/local-servers/local-servers.ts, real `spawn`) with two children: the
// Rust probe (crates/local-server/src/bin/probe.rs, the child of the Tauri app with fake services) and the Electron
// child's code as a probe (tools/ts-child.ts). Both run the same scenarios and must give the same transcript.
//   $OBC/tools/heavy.sh cargo build -p codebot-local-server --bin codebot-local-server-probe
//   CODEBOT_LOCAL_SERVER_PROBE_BIN=<target>/debug/codebot-local-server-probe PATH=<node 24>/bin:$PATH \
//     node_modules/.bin/vitest run --config crates/local-server/tools/vitest.config.ts
// Covered: the start (secret, data folder, READY, attach), publish, the members relay (answer, a failed read, a list
// the desktop app sends by itself, the time limit), the marketplace relay (a read, an install, a refused path, a
// download, an account error, a refused method, the time limit), the WORKING delay, the stop, a crash and its restart,
// a start that fails.
import { type ChildProcess, type SpawnOptions, spawn as spawnProcess } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, realpathSync, renameSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { isAgentSummary } from "@codebot/contracts/ipc";
import { Effect, Exit } from "effect";
import { describe, expect, it } from "vitest";
import type { RemoteMemberRecord } from "../../../src/main/central-auth-records";
import { LOCAL_SERVER_ENVIRONMENT } from "../../../src/main/local-server-child";
import { LOCAL_SERVERS_FILE } from "../../../src/main/local-servers/local-server-registry";
import { LocalServers, type LocalServersOptions } from "../../../src/main/local-servers/local-servers";
import type { LocalServerAttachInput } from "../../../src/main/remote-server-manager";
import { RemoteWorkflowError } from "../../../src/main/remote-service-effects";
import { onJsonLines } from "../../../src/main/rust-bridge/json-lines";

const PROBE_BIN = process.env.CODEBOT_LOCAL_SERVER_PROBE_BIN ?? "";
const TS_CHILD = fileURLToPath(new URL("./ts-child.ts", import.meta.url));
const CHILDREN = [
  { name: "rust", command: { executable: PROBE_BIN, args: [] as string[] } },
  { name: "ts", command: { executable: process.execPath, args: ["--import", "tsx", TS_CHILD] } },
] as const;
const MACHINE_TOKEN = "machine-token-of-the-server-on-this-computer";
const SERVER_ID = "server-on-this-computer";
const MEMBERS_UNAVAILABLE = "The desktop app did not read the account directory.";
const MEMBER: RemoteMemberRecord = {
  membershipId: "m-1",
  email: "ada@example.com",
  name: "Ada   Lovelace",
  avatarUrl: null,
  role: "member",
  status: "active",
  createdAt: 1.5,
};
const AGENT = {
  id: "agent-1",
  name: "Builder",
  title: "",
  description: "",
  notifications: true,
  provider: "codex",
  model: "gpt-5",
  reasoningEffort: "high",
  threadId: null,
  workspacePath: "/work",
  preview: "Working   on it",
  updatedAt: null,
  avatarSeed: "seed-1",
  avatarHue: null,
  avatarUrl: "https://example.com/a.png",
  score: 1e21,
};

const transcripts = new Map<string, { lines: string[]; log: unknown[] }>();

interface Account {
  members: () => Effect.Effect<RemoteMemberRecord[], RemoteWorkflowError>;
  request: (path: string, init: RequestInit) => Effect.Effect<unknown, RemoteWorkflowError>;
  download: (path: string) => Effect.Effect<Uint8Array, RemoteWorkflowError>;
  reads: { path: string; init?: RequestInit }[];
}

interface Spawned {
  child: ChildProcess;
  secret: string | undefined;
  lines: string[];
  exit: Promise<{ code: number | null; signal: string | null }>;
}

async function until(test: () => boolean, what: string, limitMs = 20_000): Promise<void> {
  const deadline = Date.now() + limitMs;
  while (!test()) {
    if (Date.now() > deadline) throw new Error(`timed out: ${what}`);
    await new Promise((resolve) => setTimeout(resolve, 10));
  }
}

function setUp(command: { executable: string; args: readonly string[] }, config: Record<string, unknown>) {
  const root = realpathSync(mkdtempSync(join(tmpdir(), "codebot-local-server-parity-")));
  const probe = join(root, "probe");
  mkdirSync(join(probe, "triggers"), { recursive: true });
  writeFileSync(join(probe, "config.json"), JSON.stringify(config));
  process.env.CODEBOT_LOCAL_SERVER_PROBE = probe;
  const parentLog: string[] = [];
  const spawned: Spawned[] = [];
  const account: Account = {
    members: () => Effect.succeed([MEMBER]),
    request: () => Effect.succeed(null),
    download: () => Effect.succeed(new Uint8Array()),
    reads: [],
  };
  const options: LocalServersOptions = {
    registryPath: join(root, LOCAL_SERVERS_FILE),
    userDataRoot: join(root, "local-servers"),
    agentRoot: join(root, "CodeBot", "Servers"),
    runtimeRoot: join(root, "provider-runtimes"),
    cipher: {
      encrypt: (value) => Buffer.from(`sealed:${value}`).reverse(),
      decrypt: (value) => Buffer.from(value).reverse().toString().slice("sealed:".length),
    },
    remoteServers: {
      setThisComputerServers: () => undefined,
      setRegisteredThisComputerServers: () => undefined,
      attachLocalServer: (input: LocalServerAttachInput) =>
        Effect.succeed({
          notificationsMuted: false,
          notificationsMutedUntil: null,
          notificationLevel: "all",
          id: input.serverId,
          kind: "remote",
          apiUrl: input.apiUrl,
          remoteDesktopAvailable: false,
          logoUrl: null,
          name: "Design studio",
          role: "owner",
          state: "online",
          active: false,
          thisComputer: true,
        }),
      detachLocalServer: () => Effect.void,
    },
    account: {
      accountId: () => "account-1",
      register: () => Effect.void,
      credential: () => MACHINE_TOKEN,
      listMembers: () => Effect.suspend(() => account.members()),
      remove: () => Effect.void,
      apiOrigin: "https://api.codebot.example",
      requestAuthorized: (path, init) =>
        Effect.suspend(() => {
          account.reads.push({ path, init });
          return account.request(path, init);
        }),
      downloadAuthorized: (path) =>
        Effect.suspend(() => {
          account.reads.push({ path });
          return account.download(path);
        }),
    },
    command,
    trash: (path) => Promise.resolve(rmSync(path, { recursive: true, force: true })),
    log: {
      info: (message) => parentLog.push(message),
      warn: (message, detail) => parentLog.push(`${message} ${detail === undefined ? "" : String(detail)}`),
    },
    platform: process.platform,
    spawn: (executable: string, args: readonly string[], spawnOptions: SpawnOptions) => {
      const child = spawnProcess(executable, args, spawnOptions);
      const lines: string[] = [];
      if (child.stdout) onJsonLines(child.stdout, (line) => lines.push(line));
      const exit = new Promise<{ code: number | null; signal: string | null }>((resolve) =>
        child.once("exit", (code, signal) => resolve({ code, signal })),
      );
      spawned.push({ child, secret: spawnOptions.env?.[LOCAL_SERVER_ENVIRONMENT.secret], lines, exit });
      return child;
    },
  };
  const local = new LocalServers(options);
  let triggers = 0;
  const log = (): Record<string, unknown>[] => {
    try {
      // Only lines that end with a newline are whole; the child may be in the middle of a write.
      const text = readFileSync(join(probe, "log.jsonl"), "utf8");
      return text
        .slice(0, text.lastIndexOf("\n") + 1)
        .split("\n")
        .filter(Boolean)
        .map((line) => JSON.parse(line));
    } catch {
      return [];
    }
  };
  const matches = (entry: Record<string, unknown>, like: Record<string, unknown>) =>
    Object.entries(like).every(([key, value]) => JSON.stringify(entry[key]) === JSON.stringify(value));
  return {
    root,
    local,
    account,
    spawned,
    parentLog,
    log,
    trigger(value: unknown) {
      triggers += 1;
      const name = String(triggers).padStart(4, "0");
      writeFileSync(join(probe, "triggers", `${name}.tmp`), JSON.stringify(value));
      renameSync(join(probe, "triggers", `${name}.tmp`), join(probe, "triggers", `${name}.json`));
    },
    async logged(like: Record<string, unknown>): Promise<Record<string, unknown>> {
      await until(() => log().some((entry) => matches(entry, like)), `log entry ${JSON.stringify(like)}`);
      return log().find((entry) => matches(entry, like)) as Record<string, unknown>;
    },
    cleanUp() {
      rmSync(root, { recursive: true, force: true });
    },
  };
}

const calls = (log: Record<string, unknown>[]) =>
  log.flatMap((entry) => (typeof entry.call === "string" ? [entry.call] : []));

describe.each(CHILDREN)("the $name child with the desktop app's LocalServers", ({ name, command }) => {
  it("starts, publishes, relays the members and the marketplace, reports working agents and stops", async () => {
    expect(name === "ts" || PROBE_BIN !== "").toBe(true);
    const run = setUp(command, { membersTimeoutMs: 400, marketplaceTimeoutMs: 400 });
    try {
      await Effect.runPromise(run.local.load());
      await Effect.runPromise(run.local.initialize());
      const summary = await Effect.runPromise(run.local.create("Design studio", "device"));
      expect(summary.id).toBe(SERVER_ID);
      expect(summary.apiUrl).toBe("http://127.0.0.1:45123");
      expect(run.local.list().servers).toEqual([{ serverId: SERVER_ID, name: "Design studio", published: true }]);
      const [first] = run.spawned;
      expect(first?.secret?.length).toBeGreaterThanOrEqual(32);
      await run.logged({ call: "publishLocalServer.done" });
      const start = await run.logged({ event: "start" });
      expect(start.child).toBe(true);
      expect(start.left).toEqual([]);
      expect(String(start.userData).startsWith(join(run.root, "local-servers"))).toBe(true);
      expect(await run.logged({ call: "configure" })).toEqual({
        call: "configure",
        serverName: "Design studio",
        username: "owner",
        password: first?.secret,
      });
      expect(await run.logged({ call: "useHostCredential" })).toEqual({
        call: "useHostCredential",
        hostId: SERVER_ID,
        machineToken: MACHINE_TOKEN,
      });

      // Members.
      run.trigger({ members: "m1" });
      expect((await run.logged({ result: "members", tag: "m1" })).ok).toEqual([MEMBER]);
      run.account.members = () => Effect.fail(new RemoteWorkflowError({ cause: new Error("Directory down.") }));
      run.trigger({ members: "m2" });
      expect((await run.logged({ result: "members", tag: "m2" })).error).toBe(MEMBERS_UNAVAILABLE);
      run.account.members = () => Effect.succeed([{ ...MEMBER, membershipId: "m-2" }]);
      run.local.sendMembers(SERVER_ID);
      await run.logged({ call: "applyAccountDirectory", members: [{ ...MEMBER, membershipId: "m-2" }] });
      run.account.members = () => Effect.never;
      const asked = Date.now();
      run.trigger({ members: "m3" });
      expect((await run.logged({ result: "members", tag: "m3" })).error).toBe(MEMBERS_UNAVAILABLE);
      expect(Date.now() - asked).toBeGreaterThanOrEqual(400);

      // Marketplace.
      run.account.request = (path) =>
        path.endsWith("/install")
          ? Effect.fail(new RemoteWorkflowError({ cause: new Error("Payment required.") }))
          : Effect.succeed({ a: [1, 2.5, " "] });
      run.account.download = () => Effect.succeed(new Uint8Array([0, 1, 2, 255]));
      run.trigger({ marketplace: { tag: "k1", path: "/v1/skills/s1" } });
      expect((await run.logged({ result: "marketplace", tag: "k1" })).ok).toEqual({ a: [1, 2.5, " "] });
      run.trigger({
        marketplace: { tag: "k2", path: "/v1/skills/s1/install", method: "POST", body: '{"receiptId":"r-1","x":1}' },
      });
      expect((await run.logged({ result: "marketplace", tag: "k2" })).error).toBe("Payment required.");
      run.trigger({ marketplace: { tag: "k3", path: "/v1/skills/mine" } });
      expect((await run.logged({ result: "marketplace", tag: "k3" })).error).toBe("Request failed.");
      run.trigger({ marketplace: { tag: "k4", path: "/v1/skills/s1/content", download: true } });
      expect((await run.logged({ result: "marketplace", tag: "k4" })).ok).toBe("000102ff");
      run.trigger({ marketplace: { tag: "k5", path: "/v1/skills/s1", method: "PUT" } });
      expect((await run.logged({ result: "marketplace", tag: "k5" })).error).toBe("Request failed.");
      expect(run.account.reads).toEqual([
        { path: "/v1/skills/s1", init: { method: "GET" } },
        {
          path: "/v1/skills/s1/install",
          init: { method: "POST", headers: { "Content-Type": "application/json" }, body: '{"receiptId":"r-1"}' },
        },
        { path: "/v1/skills/s1/content" },
      ]);
      run.account.request = () => Effect.never;
      const read = Date.now();
      run.trigger({ marketplace: { tag: "k6", path: "/v1/skills/s2" } });
      expect((await run.logged({ result: "marketplace", tag: "k6" })).error).toBe("Request failed.");
      expect(Date.now() - read).toBeGreaterThanOrEqual(400);

      // WORKING.
      expect(isAgentSummary(AGENT)).toBe(true);
      run.trigger({ working: [AGENT] });
      await new Promise((resolve) => setTimeout(resolve, 50));
      const evented = Date.now();
      run.trigger({ event: "event" });
      await until(() => run.local.workingAgents().length === 1, "the working agents");
      expect(Date.now() - evented).toBeGreaterThanOrEqual(100);
      expect(run.local.workingAgents()).toEqual([{ ...AGENT, avatarUrl: null }]);
      run.trigger({ working: [] });
      run.trigger({ event: "event" });
      await until(() => run.local.workingAgents().length === 0, "no working agents");

      // Stop: end of the control input and SIGTERM, well within the grace time.
      const stopping = Date.now();
      await Effect.runPromise(run.local.stop());
      expect(Date.now() - stopping).toBeLessThan(3_000);
      expect(await first?.exit).toEqual({ code: 0, signal: null });
      await run.logged({ event: "exit", code: 0 });
      expect(run.spawned).toHaveLength(1);
      transcripts.set(name, {
        lines: (first?.lines ?? []).map((line) => line.replace(/"id":"[0-9a-f-]{36}"/u, '"id":"<id>"')),
        // The data folder and the owner secret differ per run (`LocalServers` makes a random secret for each server;
        // the start test above checks that the child configures the team with it).
        log: run
          .log()
          .map((entry) =>
            entry.event === "start"
              ? { ...entry, userData: "<user data>" }
              : entry.call === "configure"
                ? { ...entry, password: "<secret>" }
                : entry,
          ),
      });
      expect(calls(run.log())).toEqual([
        "configure",
        "startLoopbackOnly",
        "useHostCredential",
        "reconnect",
        "setAccountPrincipal",
        "syncRoutes",
        "publishLocalServer",
        "publishLocalServer.done",
        "applyAccountDirectory",
      ]);
    } finally {
      await Effect.runPromise(run.local.stop());
      run.cleanUp();
    }
  });

  it("restarts a child that crashed", async () => {
    const run = setUp(command, { configured: true });
    try {
      await Effect.runPromise(run.local.load());
      await Effect.runPromise(run.local.initialize());
      await Effect.runPromise(run.local.create("Design studio", "device"));
      run.trigger({ exit: 3 });
      expect(await run.spawned[0]?.exit).toEqual({ code: 3, signal: null });
      await until(
        () => run.parentLog.some((line) => line.startsWith("A server on this computer stopped (code 3, signal none).")),
        "the stop",
      );
      await until(() => run.local.list().servers[0]?.published === true && run.spawned.length === 2, "the restart");
      await until(() => run.log().filter((entry) => entry.event === "start").length === 2, "the second start");
      expect(calls(run.log()).filter((call) => call === "configure")).toEqual([]);
    } finally {
      await Effect.runPromise(run.local.stop());
      run.cleanUp();
    }
  });

  it("fails the start of a child without an identity", async () => {
    const run = setUp(command, { identity: null });
    try {
      await Effect.runPromise(run.local.load());
      await Effect.runPromise(run.local.initialize());
      const exit = await Effect.runPromiseExit(run.local.create("Design studio", "device"));
      expect(Exit.isFailure(exit)).toBe(true);
      expect(await run.spawned[0]?.exit).toEqual({ code: 0, signal: null });
      await run.logged({
        event: "error",
        message: "CodeBot failed to start:",
        error: "The local server has no identity or API address.",
      });
      expect(run.spawned[0]?.lines).toEqual([]);
    } finally {
      await Effect.runPromise(run.local.stop());
      run.cleanUp();
    }
  });
});

describe("both children", () => {
  it("give the same transcript", () => {
    const rust = transcripts.get("rust");
    const ts = transcripts.get("ts");
    expect(rust && ts).toBeTruthy();
    expect(rust?.lines).toEqual(ts?.lines);
    const sorted = (log: unknown[]) => log.map((entry) => JSON.stringify(entry)).sort();
    expect(sorted(rust?.log ?? [])).toEqual(sorted(ts?.log ?? []));
  });
});
