// biome-ignore-all lint: fixture recorder script, run by hand; it feeds loose JSON to the code under test.
// Records tests/fixtures/session_settings.json: the REAL `SessionSettings` class of the Electron app
// (`src/backend/agent/session-settings.ts`) on fakes of its options (RT-WIRE3-B, `session_settings.rs`), and the REAL
// decoders `parseSetAgentSessionSetting` / `parseResetAgentSessionSetting`.
//
// Each scenario has one agent, a fake provider client (its settings snapshot; a set changes `currentValue`), the
// busy flags, the active session, the thread `ensureThread` gives and whether a runtime refresh waits. Each call
// (`read`, `set`, `reset`) keeps its result or its error message and the steps it took on the fakes, in order. The
// Rust test runs `session_settings::{read, set, reset}` on the same fakes and compares both.
// Run from the repo root:  $OBC/tools/heavy.sh node_modules/.bin/tsx crates/agent-host/tools/record-session-settings.ts
import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const root = join(here, "..", "..", "..");
const out = join(here, "..", "tests", "fixtures");
mkdirSync(out, { recursive: true });

const { Effect } = await import("effect");
const { SessionSettings } = await import(join(root, "src/backend/agent/session-settings.ts"));
const { parseSetAgentSessionSetting, parseResetAgentSessionSetting } = await import(
  join(root, "packages/contracts/src/ipc-agent-session-settings.ts")
);

const select = (id: string, current: string, values: string[]) => ({
  id,
  name: id.toUpperCase(),
  type: "select",
  currentValue: current,
  options: values.map((value) => ({ value, name: value })),
});
const boolean = (id: string, current: boolean) => ({
  id,
  name: id.toUpperCase(),
  category: "mode",
  type: "boolean",
  currentValue: current,
});

const kimi = { id: "a1", name: "Kim", provider: "kimi", model: "kimi-k3", threadId: "t1" };
const options = () => [select("style", "plain", ["plain", "terse", "loud"]), boolean("verbose", false)];

const scenarios: any[] = [
  {
    name: "an idle agent with a settings client",
    agent: kimi,
    client: { reads: true, snapshot: { options: options() } },
    ensureThread: "ext-1",
    calls: [
      { op: "read", agentId: "a1" },
      { op: "set", input: { agentId: "a1", settingId: "style", value: "terse" } },
      { op: "set", input: { agentId: "a1", settingId: "verbose", value: true } },
      { op: "set", input: { agentId: "a1", settingId: "style", value: "shout" } },
      { op: "set", input: { agentId: "a1", settingId: "verbose", value: "yes" } },
      { op: "set", input: { agentId: "a1", settingId: "missing", value: "x" } },
      { op: "reset", input: { agentId: "a1", settingId: "style" } },
      { op: "reset", input: { agentId: "a1", settingId: "verbose" } },
      { op: "read", agentId: "gone" },
    ],
  },
  {
    name: "saved values that the session does not have yet",
    agent: {
      ...kimi,
      sessionSettingOverrides: { kimi: { style: "loud", verbose: true, gone: "x" }, codex: { other: true } },
      sessionSettingResets: ["codex"],
    },
    client: { reads: true, snapshot: { options: options() } },
    ensureThread: "ext-2",
    calls: [
      { op: "read", agentId: "a1" },
      { op: "set", input: { agentId: "a1", settingId: "style", value: "terse" } },
      { op: "read", agentId: "a1" },
    ],
  },
  {
    name: "a reset that waits for a fresh session",
    agent: { ...kimi, sessionSettingOverrides: { kimi: { style: "terse" } }, sessionSettingResets: ["kimi"] },
    client: { reads: true, snapshot: { options: options() } },
    ensureThread: "ext-3",
    refreshPending: true,
    calls: [
      { op: "read", agentId: "a1" },
      { op: "reset", input: { agentId: "a1", settingId: "style" } },
    ],
  },
  {
    name: "a busy agent reads the active session",
    agent: { ...kimi, sessionSettingOverrides: { kimi: { style: "loud" } } },
    client: { reads: true, snapshot: { options: options() } },
    busy: true,
    activeSession: "ext-busy",
    calls: [
      { op: "read", agentId: "a1" },
      { op: "set", input: { agentId: "a1", settingId: "style", value: "terse" } },
    ],
  },
  {
    name: "a busy provider context without an active session",
    agent: { ...kimi, threadId: undefined },
    client: { reads: true, snapshot: { options: options() } },
    contextBusy: true,
    calls: [{ op: "read", agentId: "a1" }],
  },
  {
    name: "a client without session settings",
    agent: { id: "a2", name: "Cody", provider: "codex", model: "gpt-6", threadId: "t2" },
    client: { reads: false, snapshot: { options: [] } },
    ensureThread: "ext-4",
    calls: [
      { op: "read", agentId: "a2" },
      { op: "set", input: { agentId: "a2", settingId: "style", value: "terse" } },
      { op: "reset", input: { agentId: "a2", settingId: "style" } },
    ],
  },
  {
    name: "a custom agent and a client that is not ready",
    agent: { id: "a3", name: "Acme", provider: "acp", model: "acp:custom-7/default", threadId: "t3" },
    client: { reads: true, snapshot: { options: options() } },
    notReady: "The provider CLI is not ready.",
    calls: [
      { op: "read", agentId: "a3" },
      { op: "reset", input: { agentId: "a3", settingId: "style" } },
    ],
  },
  {
    name: "a settings read that fails",
    agent: kimi,
    client: { reads: true, snapshot: { options: options() }, readFails: "The session is gone." },
    ensureThread: "ext-5",
    calls: [{ op: "read", agentId: "a1" }],
  },
];

const run = async (scenario: any) => {
  const agent = structuredClone(scenario.agent);
  if (agent.threadId === undefined) delete agent.threadId;
  let snapshot = structuredClone(scenario.client.snapshot);
  let log: string[] = [];
  const client: any = {};
  if (scenario.client.reads) {
    client.readSessionSettings = (threadId: string) => {
      log.push(`readSessionSettings ${threadId}`);
      if (scenario.client.readFails) return Effect.fail({ cause: new Error(scenario.client.readFails) });
      return Effect.succeed(structuredClone(snapshot));
    };
    client.setSessionSetting = (threadId: string, id: string, value: unknown) => {
      log.push(`setSessionSetting ${threadId} ${id} ${JSON.stringify(value)}`);
      snapshot = {
        ...snapshot,
        options: snapshot.options.map((option: any) =>
          option.id === id ? { ...option, currentValue: value } : option,
        ),
      };
      return Effect.succeed(structuredClone(snapshot));
    };
  }
  const settings = new SessionSettings({
    store: {
      list: () => [agent],
      database: {
        activeProviderSession: (threadId: string, provider: string) => {
          log.push(`activeProviderSession ${threadId} ${provider}`);
          return scenario.activeSession ? { externalSessionId: scenario.activeSession } : undefined;
        },
      },
      setSessionSettingOverrides: (agentId: string, overrides: any, resetIdentity?: string) => {
        log.push(`save ${agentId} ${JSON.stringify(overrides)} ${resetIdentity ?? "-"}`);
        agent.sessionSettingOverrides = overrides;
        if (resetIdentity)
          agent.sessionSettingResets = [...new Set([...(agent.sessionSettingResets ?? []), resetIdentity])];
      },
    },
    providers: {
      ensureAgentClient: () => {
        log.push("ensureAgentClient");
        return Effect.succeed(client);
      },
      clientForAgent: () => {
        log.push("clientForAgent");
        return client;
      },
      requireReadyClientForAgent: () => {
        log.push("requireReadyClient");
        if (scenario.notReady) throw new Error(scenario.notReady);
        return client;
      },
    },
    threads: {
      providerContextBusy: () => {
        log.push("providerContextBusy");
        return Boolean(scenario.contextBusy);
      },
      applyPendingRuntimeRefresh: () => {
        log.push("applyPendingRuntimeRefresh");
        return Effect.void;
      },
      ensureThread: () => {
        log.push("ensureThread");
        return Effect.succeed(scenario.ensureThread);
      },
      refreshAgentRuntime: (agentId: string) => {
        log.push(`refreshAgentRuntime ${agentId}`);
        return Effect.void;
      },
      runtimeRefreshPending: () => {
        log.push("runtimeRefreshPending");
        return Boolean(scenario.refreshPending);
      },
    },
    drain: {
      taskFor: () => {
        log.push("drain");
        return undefined;
      },
      holdSessionSettings: () => {
        log.push("hold");
        return () => log.push("release");
      },
    },
    busy: () => {
      log.push("busy");
      return Boolean(scenario.busy);
    },
    exclusive: (work: () => any) => work(),
    changed: (agentId: string) => log.push(`changed ${agentId}`),
  });
  const calls = [];
  for (const call of scenario.calls) {
    log = [];
    const effect =
      call.op === "read"
        ? settings.read(call.agentId)
        : call.op === "set"
          ? settings.set(call.input)
          : settings.reset(call.input);
    const exit: any = await Effect.runPromiseExit(effect);
    let result: any;
    if (exit._tag === "Success") result = { ok: exit.value };
    else {
      const failure = exit.cause.reasons?.[0]?.error ?? exit.cause.failures?.[0] ?? exit.cause;
      result = { error: failure?.cause?.message ?? failure?.message ?? String(failure) };
    }
    calls.push({ ...call, ...result, steps: log });
  }
  return { ...scenario, calls };
};

const decoders: any[] = [];
const decode = (kind: "set" | "reset", input: unknown) => {
  try {
    const parsed = kind === "set" ? parseSetAgentSessionSetting(input) : parseResetAgentSessionSetting(input);
    decoders.push({ kind, input: input === undefined ? null : input, ok: parsed });
  } catch (error: any) {
    decoders.push({ kind, input: input === undefined ? null : input, error: error.message });
  }
};
for (const input of [
  { agentId: "a", settingId: "s", value: "x" },
  { agentId: "a", settingId: "s", value: false },
  { agentId: "a", settingId: "s", value: 1 },
  { agentId: "a", settingId: "s", value: null },
  { agentId: "a", settingId: "s" },
  { agentId: "", settingId: "s", value: "x" },
  { agentId: "a".repeat(129), settingId: "s", value: "x" },
  { agentId: "a", settingId: "s".repeat(257), value: "x" },
  { agentId: "a", settingId: "s", value: "v".repeat(4097) },
  { agentId: "a", settingId: "s", value: "😀".repeat(2048) },
  { agentId: "a", settingId: "s", value: "😀".repeat(2049) },
  { agentId: "a", settingId: "s", value: "x", extra: 1 },
  ["a", "s", "x"],
  "a",
  null,
]) {
  decode("set", input);
}
for (const input of [
  { agentId: "a", settingId: "s" },
  { agentId: "a", settingId: "" },
  { agentId: "a", settingId: "s", value: "x" },
  { agentId: 5, settingId: "s" },
  null,
]) {
  decode("reset", input);
}

const fixture = { scenarios: [] as any[], decoders };
for (const scenario of scenarios) fixture.scenarios.push(await run(scenario));
writeFileSync(join(out, "session_settings.json"), `${JSON.stringify(fixture, null, 2)}\n`);
console.log(
  `session_settings.json: ${fixture.scenarios.length} scenarios, ${fixture.scenarios.reduce((n, s) => n + s.calls.length, 0)} calls, ${decoders.length} decoder cases`,
);
