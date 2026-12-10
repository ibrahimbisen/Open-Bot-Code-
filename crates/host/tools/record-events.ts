// biome-ignore-all lint: fixture recorder, run by hand with bun.
// Records the answers of Electron's event channels (`events-handlers.ts` over `HostEventsService`) with fakes of the
// routine records, API keys, route store, cipher and relay, the same fakes as `tests/events.rs`. Writes
// `tests/fixtures/events.json`; `tests/events.rs` (`the_answers_match_the_electron_recording`) replays it. Run:
//   ~/Developer/heavy-lock.sh ~/.bun/bin/bun crates/host/tools/record-events.ts
// Random parts (secrets, delivery ids) are written as patterns: `whsec_<44>`.
import { plugin } from "bun";
import { writeFileSync } from "node:fs";
import { join } from "node:path";

const handlers = new Map<string, (event: unknown, payload: unknown) => Promise<unknown>>();
const inert = (): unknown =>
  new Proxy(function () {}, { get: (_t, key) => (key === "then" ? undefined : inert()), apply: () => undefined });
plugin({
  name: "electron-capture",
  setup(build) {
    build.module("electron", () => {
      const exports: Record<string, unknown> = {};
      for (const name of ["app", "safeStorage", "BrowserWindow", "webContents", "shell", "dialog", "net", "session"])
        exports[name] = inert();
      exports.ipcMain = { handle: (channel: string, listener: never) => handlers.set(channel, listener) };
      exports.default = exports;
      return { loader: "object", exports };
    });
  },
});

const { Effect } = await import("effect");
const { HostEventsService } = await import("../../../src/main/host-events-service");
const { eventsIpcHandlers } = await import("../../../src/main/ipc/events-handlers");
const { signWebhookBody } = await import("../../../src/main/webhook-security");

type Owner = { kind: string; id: string };
const same = (a: Owner, b: Owner) => a.kind === b.kind && a.id === b.id;

function fixture() {
  const state = {
    owners: [{ kind: "agent", id: "a1" }] as Owner[],
    routines: [] as Array<[Owner, any]>,
    keys: new Map<string, string>(),
    received: [] as unknown[],
    answer: null as unknown,
    failKeySave: false,
    principal: "u1" as string | null,
  };
  const routes: any[] = [];
  const routeStore = {
    find: (routeId: string) => routes.find((route) => route.routeId === routeId) ?? null,
    list: () => routes.map((route) => ({ ...route })),
    setUrl: (routeId: string, url: string | null) => {
      for (const route of routes) if (route.routeId === routeId) route.url = url;
    },
    replaceRouteId: (routeId: string) => {
      const route = routes.find((item) => item.routeId === routeId);
      if (!route) return null;
      route.routeId = "replaced";
      route.url = null;
      return "replaced";
    },
    rotateSecret: (owner: Owner, routineId: string, secretCiphertext: string) => {
      const route = routes.find((item) => same(item.owner, owner) && item.routineId === routineId);
      if (!route) throw new Error("This routine no longer exists.");
      route.secretCiphertext = secretCiphertext;
    },
    hasWorkflowRoute: () => false,
    rotateWorkflowSecret: () => false,
    pendingRevocations: () => [],
    clearRevocation: () => {},
    listReceipts: (_kind: string, _routineId: string, limit: number) => [{ limit }],
  };
  const records = {
    routes: routeStore,
    ownerExists: (owner: Owner) => state.owners.some((known) => same(known, owner)),
    list: (owner: Owner) => state.routines.filter(([o]) => same(o, owner)).map(([, r]) => r),
    get: (owner: Owner, id: string) => state.routines.find(([o, r]) => same(o, owner) && r.id === id)?.[1] ?? null,
    save: (owner: Owner, id: string | undefined, input: any) => {
      const routineId = id ?? `r${state.routines.length + 1}`;
      const record = { id: routineId, ownerId: owner.id, ...input, createdAt: "2026-01-01T00:00:00.000Z", updatedAt: "2026-01-01T00:00:00.000Z" };
      state.routines = state.routines.filter(([o, r]) => !(same(o, owner) && r.id === routineId));
      state.routines.push([owner, record]);
      return record;
    },
    listRuns: () => [],
    changed: () => {},
    delete: () => Effect.void,
    test: () => Effect.void,
    receiveWebhook: (_owner: Owner, _id: string, event: unknown) => {
      state.received.push(event);
      return Effect.succeed(state.answer ?? { kind: "started", run: { id: "run-1" } });
    },
  };
  const agentKeys = {
    save: (agentId: string, name: string, value: string) =>
      state.failKeySave
        ? Effect.fail({ cause: new Error("The API key could not be saved.") })
        : Effect.sync(() => void state.keys.set(`${agentId}/${name}`, value)),
    has: (agentId: string, name: string) => Effect.succeed(state.keys.has(`${agentId}/${name}`)),
    remove: (agentId: string, name: string) => Effect.sync(() => void state.keys.delete(`${agentId}/${name}`)),
  };
  const reverse = (text: string) => [...text].reverse().join("");
  const cipher = {
    encrypt: (text: string) => Buffer.from(`enc:${reverse(text)}`),
    decrypt: (sealed: Buffer) => {
      const text = sealed.toString("utf8");
      if (!text.startsWith("enc:")) throw new Error("System secret storage is unavailable.");
      return reverse(text.slice(4));
    },
  };
  const relay = {
    connected: () => true,
    setEnabled: () => {},
    setAccountActive: () => {},
    refresh: () => {},
    ensureHost: () => Effect.void,
    registerRoute: (routeId: string) => Effect.succeed(`https://signal.test/v1/webhooks/${routeId}`),
    revokeRoute: () => Effect.void,
  };
  const events = new HostEventsService({
    routines: records as never,
    agentKeys,
    cipher: cipher as never,
    relay,
    accountPrincipal: () => state.principal,
  });
  const remoteServers = { supportsCapability: () => false, request: () => Effect.die(new Error("no server")) };
  const groups = eventsIpcHandlers({ events, remoteServers: remoteServers as never });
  for (const [name, bound] of Object.entries(groups.events))
    (bound as (channel: string) => void)(`events:${name.replace(/[A-Z]/g, (letter) => `-${letter.toLowerCase()}`)}`);
  return { state, routes, handlers: new Map(handlers) };
}

const CHANNELS: Record<string, string> = {
  getStatus: "events:get-status",
  listRoutines: "events:list-routines",
  saveRoutine: "events:save-routine",
  deleteRoutine: "events:delete-routine",
  testRoutine: "events:test-routine",
  rotateSecret: "events:rotate-secret",
  setSecret: "events:set-secret",
  giveSecretToAgent: "events:give-secret-to-agent",
  sendTestEvent: "events:send-test-event",
  listActivity: "events:list-activity",
  listRoutineRuns: "events:list-routine-runs",
};

function normalize(value: unknown): unknown {
  if (typeof value === "string") return value.startsWith("whsec_") ? `whsec_<${value.length - 6}>` : value;
  if (Array.isArray(value)) return value.map(normalize);
  if (value && typeof value === "object")
    return Object.fromEntries(Object.entries(value).map(([key, item]) => [key, normalize(item)]));
  return value;
}

const recording: Record<string, unknown> = {};
const sender = { senderFrame: { url: "codebot-app://app/index.html" } };

async function run(f: ReturnType<typeof fixture>, name: string, method: string, serverId: unknown, payload: unknown) {
  const handler = f.handlers.get(CHANNELS[method] ?? method)!;
  try {
    recording[name] = { ok: normalize((await handler(sender, { serverId, payload })) ?? null) };
  } catch (error) {
    const e = error as Error;
    recording[name] = { error: `${e.name}: ${e.message}` };
  }
}

const agent = { kind: "agent", id: "a1" };
const webhook = {
  owner: agent, name: "Hook", instruction: "Do it", active: true, timezone: "UTC",
  trigger: { kind: "webhook", eventType: "push", filters: [{ pointer: "/ref", value: "main" }] },
};
const schedule = {
  owner: agent, name: "Daily", instruction: "Do it", active: true, timezone: "UTC",
  trigger: { kind: "schedule", schedule: { kind: "daily", time: "09:00" } },
};

{
  const f = fixture();
  await run(f, "status", "getStatus", "local", null);
  await run(f, "scope-null", "getStatus", undefined, null);
  await run(f, "agent-missing", "listRoutines", "local", { owner: { kind: "agent", id: "gone" } });
  await run(f, "channel-missing", "listRoutines", "local", { owner: { kind: "channel", id: "gone" } });
  await run(f, "owner-invalid", "listRoutines", "local", { owner: { kind: "robot", id: "a" } });
  await run(f, "save-webhook", "saveRoutine", "local", webhook);
  await run(f, "list-after-save", "listRoutines", "local", { owner: agent });
  await run(f, "save-schedule", "saveRoutine", "local", schedule);
  await run(f, "rotate-schedule", "rotateSecret", "local", { owner: agent, id: "r2" });
  await run(f, "set-secret-short", "setSecret", "local", { owner: agent, id: "r1", secret: "too short" });
  await run(f, "rotate-missing", "rotateSecret", "local", { owner: agent, id: "nope" });
  await run(f, "give-channel", "giveSecretToAgent", "local", { owner: { kind: "channel", id: "c1" }, id: "r1" });
  await run(f, "activity", "listActivity", "local", { owner: agent, routineId: "r1" });
  await run(f, "runs-limit", "listRoutineRuns", "local", { owner: agent, routineId: "r1", limit: 101 });
  await run(f, "activity-gone", "listActivity", "local", { owner: agent, routineId: "gone" });
  await run(f, "remote-status", "getStatus", "s1", null);
  await run(f, "remote-list", "listRoutines", "s1", { owner: agent });
  await run(f, "remote-runs", "listRoutineRuns", "s1", { owner: agent, routineId: "r" });
  for (let index = 0; index < 64; index += 1)
    f.routes.push({ routeId: `x${index}`, owner: agent, routineId: "x", url: "u", secretCiphertext: "" });
  await run(f, "route-limit", "saveRoutine", "local", webhook);
}
{
  const f = fixture();
  await run(f, "test-save", "saveRoutine", "local", webhook);
  if (f.state.routines.length === 0) {
    process.stdout.write(`${JSON.stringify(recording, null, 1)}\n`);
    throw new Error("The webhook routine was not saved.");
  }
  const record = f.state.routines[0][1];
  f.routes.push({ routeId: "route-1", owner: agent, routineId: "r1", url: null, secretCiphertext: record.trigger.secretCiphertext });
  await run(f, "test-started", "sendTestEvent", "local", { owner: agent, id: "r1" });
  recording["test-event-data"] = (f.state.received[0] as { data: unknown }).data;
  f.state.answer = { kind: "ignored", reason: "filter" };
  await run(f, "test-ignored", "sendTestEvent", "local", { owner: agent, id: "r1" });
  f.state.answer = { kind: "ignored", reason: "busy" };
  await run(f, "test-busy", "sendTestEvent", "local", { owner: agent, id: "r1" });
  await run(f, "give-agent", "giveSecretToAgent", "local", { owner: agent, id: "r1" });
  f.state.failKeySave = true;
  await run(f, "rotate-key-fails", "rotateSecret", "local", { owner: agent, id: "r1" });
  f.state.principal = null;
  await run(f, "test-signed-out", "sendTestEvent", "local", { owner: agent, id: "r1" });
  recording["signature"] = signWebhookBody("whsec_test", "1700000000", "d1", new TextEncoder().encode('{"type":"t"}'));
}

const target = join(import.meta.dirname, "..", "tests", "fixtures", "events.json");
writeFileSync(target, `${JSON.stringify(recording, null, 1)}\n`);
process.stdout.write(`${Object.keys(recording).length} cases -> ${target}\n`);
process.exit(0);
