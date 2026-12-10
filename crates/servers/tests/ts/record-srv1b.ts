// biome-ignore-all lint: fixture recorder, run by hand with bun.
// Records the answers of the real Electron code of the groups `hostBorrow` (`host-borrow-service.ts`,
// `ipc/host-borrow-handlers.ts`) and `remoteDesktop` (`remote-desktop-manager.ts`, the `remoteDesktop` handlers of
// `ipc/team-handlers.ts`, the remote desktop methods of `RemoteServerManager`) over fake services, for the Rust
// replay in `crates/servers/tests/{host_borrow,remote_desktop}_parity.rs`. Run from the repository root:
//
//   TZ=UTC ~/Developer/heavy-lock.sh ~/.bun/bin/bun --preload ./crates/servers/tests/ts/srv1b-electron-stub.ts \
//     crates/servers/tests/ts/record-srv1b.ts
//
// Writes `crates/servers/tests/fixtures/{host_borrow,remote_desktop}.json` (then format them:
// `~/Developer/heavy-lock.sh node_modules/.bin/biome format --write crates/servers/tests/fixtures`). Uses only a
// temporary folder.
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { sourceText } from "@codebot/i18n/source";
import { Effect } from "effect";
import { IPC_ENDPOINTS } from "../../../../packages/contracts/src/ipc";
import {
  decodeHostBorrowOverview,
  decodeHostBorrowStatus,
  decodeHostBorrowStopResult,
} from "../../../../packages/contracts/src/ipc-host-borrow";
import { errorReference } from "../../../../packages/user-errors/src/reference";
import { HostBorrowService } from "../../../../src/main/host-borrow-service";
import { hostBorrowIpcHandlers } from "../../../../src/main/ipc/host-borrow-handlers";
import { teamIpcHandlers } from "../../../../src/main/ipc/team-handlers";
import { RemoteDesktopManager } from "../../../../src/main/remote-desktop-manager";
import { decodeRemoteDesktopSession } from "../../../../src/main/remote-device-decoding";
import { RemoteProtocolError, RemoteRequestError } from "../../../../src/main/remote-server-errors";
import { RemoteServerManager } from "../../../../src/main/remote-server-manager";
import { RemoteWorkflowError } from "../../../../src/main/remote-service-effects";

if (process.env.TZ !== "UTC") throw new Error("Run with TZ=UTC.");
const handlers = (globalThis as any).__srv1bHandlers as Map<string, (event: unknown, payload: unknown) => unknown>;
const fixtures = resolve(import.meta.dir, "../fixtures");
const scratch = mkdtempSync(join(tmpdir(), "srv1b-record-"));
const EVENT = { senderFrame: { url: "codebot-app://app/index.html" } };

function wire(value: unknown): unknown {
  return value === undefined ? null : JSON.parse(JSON.stringify(value));
}

function errorOf(error: unknown) {
  const name = error instanceof Error ? error.name : "";
  const carried = /^Error\[ref:(.*)\]$/u.exec(name)?.[1] ?? null;
  return { message: error instanceof Error ? error.message : String(error), reference: carried };
}

async function invoke(channel: string, payload: unknown) {
  const listener = handlers.get(channel);
  if (!listener) throw new Error(`no handler for ${channel}`);
  try {
    return { result: wire(await listener(EVENT, payload)) };
  } catch (error) {
    return { error: errorOf(error) };
  }
}

const settle = () => new Promise((done) => setTimeout(done, 30));

// ---------------------------------------------------------------- host borrow

const A1 = "a0000000000000001";
const A2 = "a0000000000000002";
const A3 = "a0000000000000003";
const A4 = "a00000000000000ff";
const LONG_NAME = `${"x".repeat(199)}😀tail`;

const WORLD = {
  serverId: "srv-1",
  members: [
    {
      id: "m-owner",
      username: "olive",
      email: null,
      name: "Olive",
      avatarUrl: null,
      role: "owner",
      createdAt: "2026-01-01T00:00:00.000Z",
      disabled: false,
    },
    {
      id: "m-admin",
      username: "ada",
      email: null,
      name: "Ada",
      avatarUrl: null,
      role: "admin",
      createdAt: "2026-01-01T00:00:00.000Z",
      disabled: false,
    },
    {
      id: "m-1",
      username: "uma",
      email: null,
      name: "",
      avatarUrl: null,
      role: "member",
      createdAt: "2026-01-01T00:00:00.000Z",
      disabled: false,
    },
    {
      id: "m-2",
      username: "max",
      email: null,
      name: LONG_NAME,
      avatarUrl: null,
      role: "member",
      createdAt: "2026-01-01T00:00:00.000Z",
      disabled: false,
    },
    {
      id: "m-3",
      username: "",
      email: null,
      name: "",
      avatarUrl: null,
      role: "member",
      createdAt: "2026-01-01T00:00:00.000Z",
      disabled: false,
    },
  ],
  levels: {
    revision: 3,
    everyone: {},
    roles: [],
    owners: { "agent-1": "m-1", "agent-2": "m-2", "agent-3": "m-admin", "agent-4": "m-gone", "agent-6": "" },
  },
  agents: [
    { id: "agent-1", provider: "codex", providerAccountId: A2 },
    { id: "agent-2", provider: "claude" },
    { id: "agent-3", provider: "codex" },
    { id: "agent-4", provider: "codex", providerAccountId: "default" },
    { id: "agent-5", provider: "codex" },
    { id: "agent-6", provider: "codex" },
  ],
  rows: [
    { provider: "codex", id: A1, label: "Work", state: "connected", email: null },
    { provider: "codex", id: A2, label: null, state: "connected", email: null },
    { provider: "claude", id: A3, label: "Home", state: "signed-out", email: null },
    { provider: "codex", id: A4, label: "Fails", state: "connected", email: null },
  ],
  working: ["agent-2", "agent-5"],
  removeFails: { account: A4, message: "The account could not be removed." },
  updateFails: { agent: "agent-4", message: "The agent is busy." },
  remote: {
    capable: ["srv-cap"],
    answers: {
      "/v1/host/borrow/status": {
        borrowable: false,
        reason: "owner-active",
        mode: "idle",
        idleMinutes: 10.0,
        hours: null,
        fallback: true,
        accounts: [{ provider: "codex", accountId: A1, label: "Work", state: "connected", extra: 1 }],
        pools: [{ provider: "codex", enabled: true }],
      },
      "/v1/host/borrow/pool/update": { borrowable: true },
      "/v1/host/borrow/accounts/remove": {
        borrowable: true,
        reason: "allowed",
        mode: "always",
        idleMinutes: 1,
        hours: { start: 60, end: 120 },
        fallback: false,
        accounts: [],
        pools: [],
      },
      "/v1/admin/host/borrow": {
        settings: { mode: "never", idleMinutes: 3, fallback: ["m-1", "m-1"] },
        ruleChosen: true,
        borrowable: false,
        reason: "never",
        idleSeconds: null,
        pausedUntil: 12,
        members: [{ memberId: "m-1", name: "", fallback: true, accounts: [], runningAgentIds: ["agent-1"] }],
      },
      "/v1/admin/host/borrow/update": { settings: { mode: "never" } },
      "/v1/admin/host/borrow/stop-all": { stopped: 2 },
    } as Record<string, unknown>,
  },
};

const START_MS = Date.UTC(2026, 11, 10, 12, 30, 0);

function borrowWorld(initialFile: string | null) {
  const folder = mkdtempSync(join(scratch, "borrow-"));
  const path = join(folder, "codebot-host-borrow-v1.json");
  if (initialFile === "<directory>") mkdirSync(path);
  else if (initialFile !== null) writeFileSync(path, initialFile);
  const state = { nowMs: START_MS, idle: null as number | null };
  const calls: unknown[] = [];
  const service = {
    listAgents: () => structuredClone(WORLD.agents),
    personAccountRows: () => structuredClone(WORLD.rows),
    updateAgent: (input: unknown, initiating: unknown, queue: unknown) => {
      calls.push({ updateAgent: { input, initiating: initiating ?? null, queue } });
      const { agentId } = input as { agentId: string };
      if (agentId === WORLD.updateFails.agent)
        return Effect.fail(new RemoteWorkflowError({ cause: new Error(WORLD.updateFails.message) }));
      return Effect.succeed({ id: agentId });
    },
    removeProviderAccount: (provider: string, accountId: string) => {
      calls.push({ removeProviderAccount: { provider, accountId } });
      if (accountId === WORLD.removeFails.account)
        return Effect.fail(new RemoteWorkflowError({ cause: new Error(WORLD.removeFails.message) }));
      return Effect.succeed({ providers: [] });
    },
    workingAgentIds: () => [...WORLD.working],
    stopTurns: (ids: ReadonlySet<string>) => {
      calls.push({ stopTurns: [...ids] });
      return Effect.succeed(ids.size);
    },
    peopleChanged: () => {
      calls.push("peopleChanged");
    },
  };
  const team = {
    configured: true,
    getIdentity: () => ({ serverId: WORLD.serverId }),
    getMember: (id: string) => structuredClone(WORLD.members.find((member) => member.id === id) ?? null),
    listMembers: () => structuredClone(WORLD.members),
    getOwnerMemberId: () => "m-owner",
  };
  const agentAccess = { levels: () => structuredClone(WORLD.levels) };
  const borrow = new HostBorrowService({
    path,
    service: service as any,
    team: team as any,
    agentAccess: agentAccess as any,
    idleSeconds: () => state.idle,
    now: () => new Date(state.nowMs),
  });
  const requests: unknown[] = [];
  const remoteServers = {
    supportsCapability: (serverId: string, capability: string) =>
      capability === "host-borrow-v1" && WORLD.remote.capable.includes(serverId),
    request: (serverId: string, path: string, decoder: (value: unknown) => unknown, init: any) => {
      requests.push({
        serverId,
        path,
        method: init?.method ?? null,
        body: init?.body ?? null,
        timeoutMs: init?.timeoutMs ?? null,
      });
      return Effect.try({
        try: () => decoder(structuredClone(WORLD.remote.answers[path])),
        catch: () =>
          new RemoteWorkflowError({
            cause: new RemoteProtocolError("protocol_error", sourceText("error.remote.unsafeData")),
          }),
      });
    },
  };
  handlers.clear();
  const group = hostBorrowIpcHandlers({
    hostBorrow: borrow,
    ownerId: () => (team.configured ? team.getOwnerMemberId() : null) ?? "owner",
    remoteServers: remoteServers as any,
  }).hostBorrow;
  for (const [name, bound] of Object.entries(group))
    (bound as (channel: string) => void)((IPC_ENDPOINTS.hostBorrow as any)[name].channel);
  return { folder, path, state, calls, requests, borrow };
}

type Step = Record<string, unknown>;

async function runBorrow(name: string, initialFile: string | null, steps: Step[]) {
  const world = borrowWorld(initialFile);
  const out: Step[] = [];
  let loadError: unknown = null;
  try {
    await Effect.runPromise(world.borrow.load());
  } catch (error) {
    loadError = { failed: true, reference: errorReference(error) ?? null };
  }
  for (const step of steps) {
    world.calls.length = 0;
    world.requests.length = 0;
    let outcome: unknown;
    if (step.op === "ipc") outcome = await invoke(step.channel as string, step.payload);
    else if (step.op === "clock") world.state.nowMs = step.nowMs as number;
    else if (step.op === "idle") world.state.idle = step.seconds as number | null;
    else if (step.op === "tick") world.borrow.tick();
    else if (step.op === "beginSignIn") world.borrow.beginSignIn(step.memberId as string, step.provider as any);
    else if (step.op === "endSignIn") world.borrow.endSignIn(step.memberId as string);
    else if (step.op === "source") {
      const source = world.borrow.source() as any;
      outcome = { result: wire(source[step.method as string](...(step.args as unknown[]))) };
    } else if (step.op === "status") {
      outcome = { result: wire(world.borrow.status(step.member as any)) };
    } else if (step.op === "borrowableFor") {
      outcome = { result: wire(world.borrow.borrowableFor(step.memberId as string)) };
    } else if (step.op === "setPool") {
      try {
        outcome = {
          result: wire(await Effect.runPromise(world.borrow.setPool(step.member as any, step.input as any))),
        };
      } catch (error) {
        outcome = { error: true };
      }
    } else if (step.op === "removeAccount") {
      try {
        outcome = {
          result: wire(
            await Effect.runPromise(
              world.borrow.removeAccount(step.member as any, step.provider as any, step.accountId as string),
            ),
          ),
        };
      } catch (error) {
        outcome = { error: true };
      }
    } else throw new Error(`unknown step ${String(step.op)}`);
    await settle();
    let file: string | null = null;
    try {
      file = readFileSync(world.path, "utf8");
    } catch {}
    out.push({ ...step, outcome: outcome ?? null, calls: wire(world.calls), requests: wire(world.requests), file });
  }
  world.borrow.close();
  rmSync(world.folder, { recursive: true, force: true });
  return { name, initialFile, startMs: START_MS, loadError, steps: out };
}

const OWNER = { serverId: "local" };
const local = (payload?: unknown) => (payload === undefined ? OWNER : { serverId: "local", payload });
const STORED = JSON.stringify({
  version: 1,
  settings: { mode: "idle", idleMinutes: 10, hours: null, fallback: ["m-2"] },
  ruleChosen: false,
  owners: { [A1]: "m-1", [A2]: "m-2", [A3]: "m-1", [A4]: "m-1", bad: "m-1" },
  pools: {
    "m-1": {
      codex: { enabled: true, rule: { minLeftPercent: 30, resetWithinHours: 12 } },
      claude: { enabled: false, rule: null },
    },
    "7": {},
  },
  hostRules: { codex: { minLeftPercent: 50, resetWithinHours: 36 }, claude: { minLeftPercent: 0 } },
});

const borrowScenarios = [
  await runBorrow("empty", null, [
    { op: "ipc", channel: "host-borrow:get-status", payload: local() },
    { op: "ipc", channel: "host-borrow:get-overview", payload: local() },
    {
      op: "ipc",
      channel: "host-borrow:set-settings",
      payload: local({ mode: "always", idleMinutes: 5.0, hours: null, fallback: ["m-1", "m-1", "m-3"] }),
    },
    {
      op: "ipc",
      channel: "host-borrow:set-pool",
      payload: local({ provider: "codex", enabled: true, rule: { minLeftPercent: 20, resetWithinHours: 5 } }),
    },
    {
      op: "ipc",
      channel: "host-borrow:set-pool",
      payload: local({ provider: "claude", enabled: false, rule: { minLeftPercent: 1, resetWithinHours: 168 } }),
    },
    {
      op: "ipc",
      channel: "host-borrow:set-pool",
      payload: local({ provider: "codex", enabled: false, rule: { minLeftPercent: 25, resetWithinHours: 5 } }),
    },
    { op: "ipc", channel: "host-borrow:set-pool", payload: local({ provider: "claude", enabled: true }) },
    {
      op: "ipc",
      channel: "host-borrow:set-pool",
      payload: local({ provider: "123", enabled: true, rule: { minLeftPercent: 2, resetWithinHours: 2 } }),
    },
    { op: "ipc", channel: "host-borrow:get-status", payload: local() },
  ]),
  await runBorrow("stored", STORED, [
    { op: "idle", seconds: 30.7 },
    { op: "ipc", channel: "host-borrow:get-overview", payload: local() },
    { op: "source", method: "personOf", args: ["agent-1"] },
    { op: "source", method: "personOf", args: ["agent-3"] },
    { op: "source", method: "personOf", args: ["agent-4"] },
    { op: "source", method: "personOf", args: ["agent-5"] },
    { op: "source", method: "personOf", args: ["agent-6"] },
    { op: "source", method: "ownerOf", args: [A1] },
    { op: "source", method: "ownerOf", args: ["bad"] },
    { op: "source", method: "fallback", args: ["m-2"] },
    { op: "source", method: "fallback", args: ["m-1"] },
    { op: "source", method: "hasOwnAccount", args: ["m-1", "codex"] },
    { op: "source", method: "hasOwnAccount", args: ["m-1", "claude"] },
    { op: "source", method: "poolOn", args: ["m-1", "codex"] },
    { op: "source", method: "poolOn", args: ["m-1", "claude"] },
    { op: "source", method: "rule", args: [null, "codex"] },
    { op: "source", method: "rule", args: [null, "claude"] },
    { op: "source", method: "rule", args: ["m-1", "codex"] },
    { op: "source", method: "rule", args: ["m-2", "codex"] },
    { op: "source", method: "mayStart", args: ["agent-1"] },
    { op: "source", method: "mayStart", args: ["agent-3"] },
    { op: "borrowableFor", memberId: "m-1" },
    { op: "borrowableFor", memberId: "m-admin" },
    { op: "status", member: { id: "m-1", role: "member" } },
    { op: "status", member: { id: "m-2", role: "member" } },
    { op: "tick" },
    { op: "tick" },
    { op: "idle", seconds: 601 },
    { op: "tick" },
    { op: "source", method: "mayStart", args: ["agent-1"] },
    { op: "ipc", channel: "host-borrow:stop-all", payload: local() },
    { op: "ipc", channel: "host-borrow:get-overview", payload: local() },
    {
      op: "ipc",
      channel: "host-borrow:set-settings",
      payload: local({ mode: "idle", idleMinutes: 10, hours: null, fallback: [] }),
    },
    {
      op: "ipc",
      channel: "host-borrow:set-settings",
      payload: local({ mode: "always", idleMinutes: 10, hours: null, fallback: [] }),
    },
    { op: "clock", nowMs: START_MS + 61 * 60_000 },
    {
      op: "ipc",
      channel: "host-borrow:set-settings",
      payload: local({ mode: "always", idleMinutes: 10, hours: { start: 600, end: 720 }, fallback: [] }),
    },
    {
      op: "ipc",
      channel: "host-borrow:set-settings",
      payload: local({ mode: "always", idleMinutes: 10, hours: { start: 1380, end: 900 }, fallback: [] }),
    },
    {
      op: "ipc",
      channel: "host-borrow:set-settings",
      payload: local({ mode: "never", idleMinutes: 10, hours: null, fallback: [] }),
    },
    { op: "status", member: { id: "m-1", role: "member" } },
    { op: "setPool", member: { id: "m-1", role: "member" }, input: { provider: "codex", enabled: false, rule: null } },
    {
      op: "setPool",
      member: { id: "m-9", role: "member" },
      input: { provider: "kimi", enabled: true, rule: { minLeftPercent: 4, resetWithinHours: 4 } },
    },
    {
      op: "setPool",
      member: { id: "m-admin", role: "admin" },
      input: { provider: "codex", enabled: true, rule: null },
    },
  ]),
  await runBorrow("accounts", STORED, [
    {
      op: "ipc",
      channel: "host-borrow:remove-account",
      payload: local({ provider: "codex", accountId: "a0000000000000009" }),
    },
    { op: "ipc", channel: "host-borrow:remove-account", payload: local({ provider: "nope", accountId: A1 }) },
    { op: "ipc", channel: "host-borrow:remove-account", payload: local({ provider: "codex", accountId: A4 }) },
    { op: "ipc", channel: "host-borrow:remove-account", payload: local({ provider: "codex", accountId: A1 }) },
    { op: "removeAccount", member: { id: "m-2", role: "member" }, provider: "codex", accountId: A3 },
    { op: "removeAccount", member: { id: "m-1", role: "member" }, provider: "claude", accountId: A3 },
    { op: "beginSignIn", memberId: "m-3", provider: "codex" },
    { op: "source", method: "pendingOwner", args: ["codex"] },
    { op: "source", method: "pendingOwner", args: ["claude"] },
    { op: "source", method: "claimNew", args: ["claude", "a00000000000000aa", "m-3"] },
    { op: "source", method: "pendingOwner", args: ["codex"] },
    { op: "source", method: "claimNew", args: ["codex", "a00000000000000bb", "m-3"] },
    { op: "source", method: "pendingOwner", args: ["codex"] },
    { op: "source", method: "ownerOf", args: ["a00000000000000bb"] },
    { op: "beginSignIn", memberId: "m-1", provider: "codex" },
    { op: "clock", nowMs: START_MS + 15 * 60_000 },
    { op: "source", method: "pendingOwner", args: ["codex"] },
    { op: "clock", nowMs: START_MS },
    { op: "endSignIn", memberId: "m-2" },
    { op: "source", method: "pendingOwner", args: ["codex"] },
    { op: "endSignIn", memberId: "m-1" },
    { op: "source", method: "pendingOwner", args: ["codex"] },
    { op: "ipc", channel: "host-borrow:get-overview", payload: local() },
  ]),
  await runBorrow("bad-payloads", STORED, [
    { op: "ipc", channel: "host-borrow:get-status", payload: null },
    { op: "ipc", channel: "host-borrow:get-status", payload: [] },
    { op: "ipc", channel: "host-borrow:get-status", payload: { serverId: "  " } },
    { op: "ipc", channel: "host-borrow:get-status", payload: { serverId: "x".repeat(129) } },
    { op: "ipc", channel: "host-borrow:get-status", payload: { serverId: 4 } },
    { op: "ipc", channel: "host-borrow:set-pool", payload: local({ provider: "", enabled: true }) },
    { op: "ipc", channel: "host-borrow:set-pool", payload: local({ provider: "codex", enabled: "yes" }) },
    {
      op: "ipc",
      channel: "host-borrow:set-pool",
      payload: local({ provider: "codex", enabled: true, rule: { minLeftPercent: 0, resetWithinHours: 3 } }),
    },
    { op: "ipc", channel: "host-borrow:set-pool", payload: { serverId: "srv-x" } },
    {
      op: "ipc",
      channel: "host-borrow:remove-account",
      payload: local({ provider: "codex", accountId: "A0000000000000001" }),
    },
    {
      op: "ipc",
      channel: "host-borrow:set-settings",
      payload: local({ mode: "sometimes", idleMinutes: 3, fallback: [] }),
    },
    {
      op: "ipc",
      channel: "host-borrow:set-settings",
      payload: local({ mode: "idle", idleMinutes: 241, fallback: [] }),
    },
    {
      op: "ipc",
      channel: "host-borrow:set-settings",
      payload: local({ mode: "idle", idleMinutes: 2.5, fallback: [] }),
    },
    {
      op: "ipc",
      channel: "host-borrow:set-settings",
      payload: local({ mode: "idle", idleMinutes: 2, fallback: "m-1" }),
    },
    {
      op: "ipc",
      channel: "host-borrow:set-settings",
      payload: local({ mode: "idle", idleMinutes: 2, fallback: Array.from({ length: 257 }, (_, i) => `m${i}`) }),
    },
    {
      op: "ipc",
      channel: "host-borrow:set-settings",
      payload: local({ mode: "idle", idleMinutes: 2, hours: { start: 0, end: 1440 }, fallback: [] }),
    },
    {
      op: "ipc",
      channel: "host-borrow:set-settings",
      payload: local({ mode: "idle", idleMinutes: 2, hours: "night", fallback: [] }),
    },
  ]),
  await runBorrow("remote", null, [
    { op: "ipc", channel: "host-borrow:get-status", payload: { serverId: "srv-old" } },
    { op: "ipc", channel: "host-borrow:get-status", payload: { serverId: "srv-cap", payload: { ignored: true } } },
    {
      op: "ipc",
      channel: "host-borrow:set-pool",
      payload: {
        serverId: "srv-cap",
        payload: { provider: "codex", enabled: true, rule: { minLeftPercent: 5, resetWithinHours: 6 }, extra: 1 },
      },
    },
    {
      op: "ipc",
      channel: "host-borrow:set-pool",
      payload: { serverId: "srv-old", payload: { provider: "codex", enabled: true } },
    },
    {
      op: "ipc",
      channel: "host-borrow:remove-account",
      payload: { serverId: "srv-cap", payload: { provider: "anything", accountId: A1 } },
    },
    { op: "ipc", channel: "host-borrow:get-overview", payload: { serverId: "srv-cap" } },
    {
      op: "ipc",
      channel: "host-borrow:set-settings",
      payload: { serverId: "srv-cap", payload: { mode: "never", idleMinutes: 9, fallback: ["m-1"] } },
    },
    { op: "ipc", channel: "host-borrow:stop-all", payload: { serverId: "srv-cap" } },
  ]),
  await runBorrow("unreadable-files", "{not json", [
    { op: "ipc", channel: "host-borrow:get-overview", payload: local() },
  ]),
  await runBorrow("bom-file", `﻿${STORED}`, [{ op: "ipc", channel: "host-borrow:get-overview", payload: local() }]),
  await runBorrow(
    "other-version",
    JSON.stringify({ version: 2, settings: { mode: "never", idleMinutes: 1, fallback: [] } }),
    [{ op: "ipc", channel: "host-borrow:get-status", payload: local() }],
  ),
  await runBorrow("directory", "<directory>", [{ op: "ipc", channel: "host-borrow:get-status", payload: local() }]),
];

function decoderCase(name: string, decode: (value: unknown) => unknown, input: unknown) {
  try {
    return { decoder: name, input, result: wire(decode(structuredClone(input))) };
  } catch (error) {
    return { decoder: name, input, error: (error as Error).message };
  }
}

const statusInputs = [
  WORLD.remote.answers["/v1/host/borrow/status"],
  WORLD.remote.answers["/v1/host/borrow/accounts/remove"],
  { ...(WORLD.remote.answers["/v1/host/borrow/accounts/remove"] as object), reason: "other" },
  {
    ...(WORLD.remote.answers["/v1/host/borrow/accounts/remove"] as object),
    accounts: [{ provider: "codex", accountId: "default", label: "x".repeat(61), state: "connected" }],
  },
  {
    ...(WORLD.remote.answers["/v1/host/borrow/accounts/remove"] as object),
    pools: [{ provider: "c", enabled: false, rule: { minLeftPercent: 100, resetWithinHours: 168 } }],
  },
  { ...(WORLD.remote.answers["/v1/host/borrow/accounts/remove"] as object), hours: undefined },
  null,
  [],
];
const overviewInputs = [
  WORLD.remote.answers["/v1/admin/host/borrow"],
  { ...(WORLD.remote.answers["/v1/admin/host/borrow"] as object), idleSeconds: -1 },
  { ...(WORLD.remote.answers["/v1/admin/host/borrow"] as object), idleSeconds: 3.5 },
  { ...(WORLD.remote.answers["/v1/admin/host/borrow"] as object), pausedUntil: undefined },
  {
    ...(WORLD.remote.answers["/v1/admin/host/borrow"] as object),
    members: [{ memberId: "", name: "n", fallback: true, accounts: [], runningAgentIds: [] }],
  },
  {
    ...(WORLD.remote.answers["/v1/admin/host/borrow"] as object),
    members: [{ memberId: "m", name: "n".repeat(201), fallback: true, accounts: [], runningAgentIds: [] }],
  },
  {
    ...(WORLD.remote.answers["/v1/admin/host/borrow"] as object),
    settings: { mode: "always", idleMinutes: 1, hours: { start: 1, end: 2 }, fallback: [] },
  },
];
const decoders = [
  ...statusInputs.map((input) => decoderCase("status", decodeHostBorrowStatus, input)),
  ...overviewInputs.map((input) => decoderCase("overview", decodeHostBorrowOverview, input)),
  ...[{ stopped: 0 }, { stopped: -1 }, { stopped: 1.5 }, {}, { stopped: 9007199254740992 }].map((input) =>
    decoderCase("stop", decodeHostBorrowStopResult, input),
  ),
];

writeFileSync(
  join(fixtures, "host_borrow.json"),
  `${JSON.stringify({ world: WORLD, scenarios: borrowScenarios, decoders }, null, 1)}\n`,
);

// ---------------------------------------------------------------- remote desktop

const SESSION = (id: string, serverId: string) => ({
  id,
  serverId,
  viewerUrl: `https://viewer.test/${id}`,
  viewerGrant: "grant",
  displays: [
    { id: "d1", label: "Main", width: 1920, height: 1080, primary: true },
    { id: "d2", label: "Side", width: 1280, height: 720, primary: false },
  ],
  selectedDisplayId: "d1",
  phase: "connected",
  transport: "p2p",
  errorCode: null,
  message: null,
  createdAt: "2026-12-10T12:00:00.000Z",
  grantExpiresAt: "2026-12-10T13:00:00.000Z",
});
const SETUP = {
  platform: "darwin",
  hostName: "Mac",
  username: "me",
  checkedAt: "2026-12-10T12:00:00.000Z",
  screenRecording: "allowed",
  accessibility: "blocked",
  service: "allowed",
  displays: "allowed",
  guiSession: "allowed",
  restartRequired: false,
  activeSessions: 0,
  message: null,
  extra: true,
};
const TEST = { active: true, mouse: false, keyboard: true, code: "1234" };

const DESKTOP_WORLD = {
  capable: ["srv-a", "srv-refuse", "srv-fail", "srv-bad", "srv-b"],
  answers: {
    "srv-a": {
      "/v1/remote-screen/setup": SETUP,
      "/v1/remote-screen/test": TEST,
      "/v1/remote-screen/sessions": SESSION("rs-a", "srv-a"),
      "/v1/remote-screen/display": null,
      "/v1/remote-screen/sessions/rs-a": null,
    },
    "srv-b": {
      "/v1/remote-screen/sessions": SESSION("rs/b 1", "srv-b"),
      "/v1/remote-screen/display": { unexpected: true },
      "/v1/remote-screen/sessions/rs%2Fb%201": { fail: { status: 500, message: "boom", code: null } },
    },
    "srv-bad": {
      "/v1/remote-screen/setup": { ...SETUP, platform: "beos" },
      "/v1/remote-screen/test": { ...TEST, code: "12a4" },
      "/v1/remote-screen/sessions": { ...SESSION("rs-bad", "srv-bad"), phase: "sleeping" },
    },
    "srv-refuse": {
      "/v1/remote-screen/sessions": {
        fail: { status: 409, message: "The host has too many sessions.", code: "session_capacity_reached" },
      },
    },
    "srv-fail": {
      "/v1/remote-screen/sessions": { fail: { status: 403, message: "Forbidden", code: "forbidden" } },
      "/v1/remote-screen/setup": { fail: { status: 502, message: "Bad gateway", code: null } },
    },
  } as Record<string, Record<string, unknown>>,
  host: {
    setup: { ...SETUP, extra: undefined },
    test: { active: false, mouse: false, keyboard: false, code: "" },
    session: SESSION("local-1", "local"),
    openFails: "reveal",
    openFailText: "The setup could not open.",
  },
};

function desktopWorld() {
  const calls: unknown[] = [];
  const events: unknown[] = [];
  const answer = (serverId: string, path: string) => DESKTOP_WORLD.answers[serverId]?.[path];
  const fakeThis = {
    supportsCapability: (serverId: string, capability: string) =>
      capability === "remote-desktop-setup" && DESKTOP_WORLD.capable.includes(serverId),
    request: (serverId: string, path: string, decoder: (value: unknown) => unknown, init: any) => {
      calls.push({
        request: {
          serverId,
          path,
          method: init?.method ?? null,
          body: init?.body ?? null,
          timeoutMs: init?.timeoutMs ?? null,
        },
      });
      if (!(serverId in DESKTOP_WORLD.answers))
        return Effect.fail(new RemoteWorkflowError({ cause: new Error(sourceText("error.remote.serverNotFound")) }));
      const value = structuredClone(answer(serverId, path)) as any;
      if (value && typeof value === "object" && "fail" in value)
        return Effect.fail(
          new RemoteWorkflowError({
            cause: new RemoteRequestError(value.fail.status, value.fail.message, value.fail.code),
          }),
        );
      return Effect.try({
        try: () => decoder(value === null ? undefined : value),
        catch: () =>
          new RemoteWorkflowError({
            cause: new RemoteProtocolError("protocol_error", sourceText("error.remote.unsafeData")),
          }),
      });
    },
  };
  const proto = RemoteServerManager.prototype as any;
  const remoteServers = {
    ...fakeThis,
    checkRemoteDesktopSetup: (serverId: string) => proto.checkRemoteDesktopSetup.call(fakeThis, serverId),
    testRemoteDesktop: (input: unknown) => proto.testRemoteDesktop.call(fakeThis, input),
    // SRV1's Rust manager (no WebRTC transport in the app): the HTTP request of `createRemoteDesktopSession`.
    createRemoteDesktopSession: (serverId: string) =>
      fakeThis.request(serverId, "/v1/remote-screen/sessions", decodeRemoteDesktopSession, {
        method: "POST",
        body: {},
        timeoutMs: 60_000,
      }),
    closeRemoteDesktopSession: (serverId: string, sessionId: string) =>
      proto.closeRemoteDesktopSession.call(fakeThis, serverId, sessionId),
    selectRemoteDesktopDisplay: (serverId: string, displayId: string) =>
      proto.selectRemoteDesktopDisplay.call(fakeThis, serverId, displayId),
  };
  const host = {
    checkRemoteDesktopSetup: () => {
      calls.push("checkRemoteDesktopSetup");
      return Effect.succeed(structuredClone(DESKTOP_WORLD.host.setup));
    },
    openRemoteDesktopSetup: (action: string) => {
      calls.push({ openRemoteDesktopSetup: action });
      if (action === DESKTOP_WORLD.host.openFails)
        return Effect.fail(new RemoteWorkflowError({ cause: new Error(DESKTOP_WORLD.host.openFailText) }));
      return Effect.void;
    },
    testLocalRemoteDesktop: (sessionId: string, action: string) => {
      calls.push({ testLocalRemoteDesktop: [sessionId, action] });
      return Effect.succeed(structuredClone(DESKTOP_WORLD.host.test));
    },
    createLocalRemoteDesktopTestSession: () => {
      calls.push("createLocalRemoteDesktopTestSession");
      return Effect.succeed(structuredClone(DESKTOP_WORLD.host.session));
    },
    closeLocalRemoteDesktopTestSession: (sessionId: string) => {
      calls.push({ closeLocalRemoteDesktopTestSession: sessionId });
      return Effect.void;
    },
  };
  // application-services.ts
  const remoteDesktop = new RemoteDesktopManager({
    createRemoteDesktopSession: (serverId) =>
      serverId === "local"
        ? (host.createLocalRemoteDesktopTestSession() as any)
        : remoteServers.createRemoteDesktopSession(serverId),
    closeRemoteDesktopSession: (serverId, sessionId) =>
      serverId === "local"
        ? (host.closeLocalRemoteDesktopTestSession(sessionId) as any)
        : remoteServers.closeRemoteDesktopSession(serverId, sessionId),
    selectRemoteDesktopDisplay: (serverId, displayId) => {
      if (serverId === "local")
        return Effect.fail(new RemoteWorkflowError({ cause: new Error(sourceText("error.app.finishLocalTest")) }));
      return remoteServers.selectRemoteDesktopDisplay(serverId, displayId);
    },
  });
  remoteDesktop.on("changed", (sessions) => events.push(wire(sessions)));
  handlers.clear();
  const group = teamIpcHandlers({
    host: host as any,
    localServers: null,
    ownerTransfers: {} as any,
    remoteDesktop,
    remoteServers: remoteServers as any,
    takePendingInvite: () => null,
  }).remoteDesktop;
  for (const [name, bound] of Object.entries(group))
    (bound as (channel: string) => void)((IPC_ENDPOINTS.remoteDesktop as any)[name].channel);
  return { calls, events, remoteDesktop };
}

async function runDesktop(name: string, steps: Step[]) {
  const world = desktopWorld();
  const out: Step[] = [];
  for (const step of steps) {
    world.calls.length = 0;
    world.events.length = 0;
    let outcome: unknown = null;
    if (step.op === "ipc") outcome = await invoke(step.channel as string, step.payload);
    else if (step.op === "stop") await Effect.runPromise(world.remoteDesktop.stop());
    else throw new Error(`unknown step ${String(step.op)}`);
    await settle();
    out.push({ ...step, outcome, calls: wire(world.calls), events: wire(world.events) });
  }
  return { name, steps: out };
}

const rd = (channel: string, payload?: unknown) => ({
  op: "ipc",
  channel: `remote-desktop:${channel}`,
  payload: payload ?? null,
});

const desktopScenarios = [
  await runDesktop("setup-and-test", [
    rd("check-setup", "local"),
    rd("check-setup", "srv-a"),
    rd("check-setup", "srv-old"),
    rd("check-setup", "srv-bad"),
    rd("check-setup", "srv-fail"),
    rd("check-setup", " "),
    rd("check-setup", { serverId: "local" }),
    rd("open-setup", "accessibility"),
    rd("open-setup", "reveal"),
    rd("open-setup", "camera"),
    rd("test", { serverId: "local", sessionId: "s1", action: "start" }),
    rd("test", { serverId: "srv-a", sessionId: "s1", action: "status" }),
    rd("test", { serverId: "srv-bad", sessionId: "s1", action: "stop" }),
    rd("test", { serverId: "srv-old", sessionId: "s1", action: "stop" }),
    rd("test", { serverId: "srv-a", sessionId: "s1", action: "go" }),
    rd("test", { serverId: "srv-a", action: "go" }),
    rd("test", { serverId: "srv-a", action: "start" }),
    rd("test", "srv-a"),
  ]),
  await runDesktop("sessions", [
    rd("list"),
    rd("connect", { serverId: "local" }),
    rd("connect", { serverId: "local" }),
    rd("connect", { serverId: "srv-a" }),
    rd("connect", { serverId: "srv-refuse" }),
    rd("connect", { serverId: "srv-fail" }),
    rd("connect", { serverId: "srv-bad" }),
    rd("connect", { serverId: "srv-unknown" }),
    rd("connect", { serverId: "srv-b" }),
    rd("connect", "srv-a"),
    rd("connect", {}),
    rd("list"),
    rd("select-display", { serverId: "local", displayId: "d2" }),
    rd("select-display", { serverId: "srv-a", displayId: "d2" }),
    rd("select-display", { serverId: "srv-b", displayId: "d2" }),
    rd("select-display", { serverId: "srv-none", displayId: "d2" }),
    rd("select-display", { serverId: "srv-a" }),
    rd("select-display", null),
    rd("list"),
    rd("disconnect", "nothing"),
    rd("disconnect", "rs/b 1"),
    rd("disconnect", "rs-a"),
    rd("disconnect", ""),
    rd("connect", { serverId: "srv-a" }),
    { op: "stop" },
    rd("list"),
  ]),
];

writeFileSync(
  join(fixtures, "remote_desktop.json"),
  `${JSON.stringify({ world: DESKTOP_WORLD, scenarios: desktopScenarios }, null, 1)}\n`,
);

rmSync(scratch, { recursive: true, force: true });
console.log(
  "recorded",
  borrowScenarios.length,
  "host borrow scenarios,",
  desktopScenarios.length,
  "remote desktop scenarios",
);
