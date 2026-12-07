import assert from "node:assert/strict";
import { mkdirSync, writeFileSync } from "node:fs";
import { mkdtemp } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import {
  type AgentProviderId,
  type AgentStatus,
  type ClientAgentModelOption,
  type CreateAgentInput,
  decodeMachineLoadReading,
  decodeMachineMetrics,
  isAgentStatus,
  type MachineLoadReading,
  type MachineMetrics,
  machineLoadReading,
  type ServerSummary,
} from "@codebot/contracts/ipc";
import {
  MACHINE_LOAD_CODECS,
  MACHINE_LOAD_FIELDS,
  MACHINE_LOAD_ROUTES,
} from "@codebot/contracts/team-protocol/machine-load-v1";
import {
  MACHINE_RESOURCES_CODECS,
  MACHINE_RESOURCES_ROUTES,
} from "@codebot/contracts/team-protocol/machine-resources-v1";
import { translateFor } from "@codebot/i18n";
import {
  MACHINE_LOAD_MAX_AGE_MS,
  MACHINE_PREFERENCE_WEIGHTS,
  type MachineFacts,
  type MachinePickPort,
  type MachinePreference,
  machineLoad,
  machinePickText,
  machineScore,
  pickMachine,
  readMachineFacts,
} from "@codebot/ui/features/servers/machine-pick";
import { Effect } from "effect";
import { MachineMetricsSampler } from "../src/main/machine-metrics";
import { removeTestFolder } from "./test-folder";

const OUT = resolve(import.meta.dirname, "../.codebot-build/machine-picker-e2e");
const GB = 1024 ** 3;
const NOW = Date.parse("2026-12-07T12:00:00.000Z");
const MODEL = "gpt-5.5";
const PROVIDER: AgentProviderId = "codex";
const ACCOUNT = "a0123456789abcdef";
const t = translateFor("en");

interface Check {
  name: string;
  passed: boolean;
  detail?: unknown;
}

const report: { passed: boolean; checks: Check[]; realMetrics?: unknown; error?: string } = {
  passed: false,
  checks: [],
};

function check(name: string, run: () => unknown): void {
  try {
    const detail = run();
    report.checks.push({ name, passed: true, ...(detail === undefined ? {} : { detail }) });
    process.stdout.write(`ok   ${name}\n`);
  } catch (error) {
    report.checks.push({ name, passed: false, detail: error instanceof Error ? error.message : String(error) });
    process.stdout.write(`FAIL ${name}\n`);
    throw error;
  }
}

function server(id: string, name: string, overrides: Partial<ServerSummary> = {}): ServerSummary {
  return {
    notificationsMuted: false,
    notificationsMutedUntil: null,
    notificationLevel: "all",
    id,
    name,
    kind: "remote",
    state: "online",
    apiUrl: `https://${id}.example.invalid`,
    remoteDesktopAvailable: false,
    logoUrl: null,
    role: "owner",
    active: false,
    ...overrides,
  };
}

function status(
  state: "available" | "sign-in-required" = "available",
  extra: { off?: boolean; account?: boolean } = {},
) {
  const value: AgentStatus = {
    phase: "ready",
    cliVersion: null,
    auth: { kind: "chatgpt", email: null },
    providers: [
      {
        id: PROVIDER,
        state,
        version: "1.0.0",
        message: null,
        ...(extra.off ? { off: true } : {}),
        ...(extra.account
          ? { accounts: [{ id: ACCOUNT, label: "Work", email: null, state: "connected" as const, message: null }] }
          : {}),
      },
    ],
    capabilities: { chat: "ready", browser: "ready", computerUse: "unavailable" },
    message: null,
    fullAccess: true,
  };
  assert.ok(isAgentStatus(value), "the status fixture is not a valid AgentStatus");
  return value;
}

function models(...ids: string[]): ClientAgentModelOption[] {
  return ids.map((id) => ({
    provider: PROVIDER,
    id,
    name: id,
    description: id,
    defaultReasoningEffort: "medium",
    supportedReasoningEfforts: ["low", "medium", "high"],
  }));
}

function metrics(
  cpuPercent: number | null,
  memoryUsed: number,
  cores: number,
  gpuPercent?: number | null,
): MachineMetrics {
  return {
    diskUsedBytes: 100 * GB,
    diskFreeBytes: 100 * GB,
    diskTotalBytes: 200 * GB,
    memoryAvailableBytes: Math.round((1 - memoryUsed) * 16 * GB),
    memoryTotalBytes: 16 * GB,
    cpuPercent,
    cpuMillicores: cores * 1000,
    ...(gpuPercent === undefined ? {} : { gpuPercent }),
    checkedAt: new Date(NOW).toISOString(),
  };
}

function facts(
  summary: ServerSummary,
  preference: MachinePreference,
  reading: MachineMetrics | null,
  receivedAt = NOW,
  agentStatus: AgentStatus | null = status(),
  listed: ClientAgentModelOption[] | null = models(MODEL),
): MachineFacts {
  return { server: summary, preference, status: agentStatus, models: listed, load: machineLoad(reading, receivedAt) };
}

const request = { provider: PROVIDER, model: MODEL };
const root = await mkdtemp(join(tmpdir(), "codebot-machine-picker-"));

try {
  const sampler = new MachineMetricsSampler(root);
  await Effect.runPromise(sampler.read());
  const real = await Effect.runPromise(sampler.read());
  report.realMetrics = real;

  check("this computer reports CPU, memory and GPU use", () => {
    assert.ok(real.cpuMillicores > 0, "no CPU count");
    assert.ok(real.cpuPercent !== null && real.cpuPercent >= 0 && real.cpuPercent <= 100, "no CPU use");
    assert.ok(real.memoryTotalBytes !== null && real.memoryTotalBytes > 0, "no memory total");
    assert.ok(real.memoryAvailableBytes !== null && real.memoryAvailableBytes >= 0, "no free memory");
    assert.ok(
      real.gpuPercent === null || (typeof real.gpuPercent === "number" && real.gpuPercent <= 100),
      "the GPU use is not a percent or null",
    );
    assert.deepEqual(decodeMachineMetrics(JSON.parse(JSON.stringify(real))), real);
    return { cpuPercent: real.cpuPercent, cores: real.cpuMillicores / 1000, gpuPercent: real.gpuPercent };
  });

  check("the Team API keeps the GPU field and still reads a host without it", () => {
    const codec = MACHINE_RESOURCES_CODECS.get(MACHINE_RESOURCES_ROUTES.metrics);
    assert.ok(codec, "no codec for the metrics route");
    const withGpu = metrics(20, 0.5, 8, 33);
    const withoutGpu = metrics(20, 0.5, 8);
    assert.deepEqual(codec.response(200, withGpu), withGpu);
    assert.deepEqual(codec.response(200, withoutGpu), withoutGpu);
    assert.deepEqual(decodeMachineMetrics(withoutGpu), withoutGpu);
    assert.equal(decodeMachineMetrics({ ...withGpu, gpuPercent: null }).gpuPercent, null);
    assert.throws(() => decodeMachineMetrics({ ...withGpu, gpuPercent: 140 }));
    assert.throws(() => codec.response(200, { ...withGpu, gpuPercent: "high" }));
  });

  check("the score uses the weight, the free CPU and the free memory", () => {
    const load = machineLoad(metrics(25, 0.5, 8), NOW);
    const score = machineScore(load, MACHINE_PREFERENCE_WEIGHTS.normal, NOW);
    assert.equal(score, 50 * 8 * 0.75 * 0.5);
    assert.equal(machineScore(load, MACHINE_PREFERENCE_WEIGHTS.prefer, NOW), 2 * (score ?? 0));
    assert.equal(machineScore(load, MACHINE_PREFERENCE_WEIGHTS.less, NOW), (score ?? 0) / 2);
    assert.equal(machineScore(load, MACHINE_PREFERENCE_WEIGHTS.manual, NOW), null);
    assert.equal(machineScore(machineLoad(metrics(95, 0.5, 8), NOW), 50, NOW), null, "a busy CPU has a score");
    assert.equal(machineScore(machineLoad(metrics(10, 0.96, 8), NOW), 50, NOW), null, "full memory has a score");
    assert.equal(
      machineScore(machineLoad(metrics(10, 0.5, 8), NOW - MACHINE_LOAD_MAX_AGE_MS - 1), 50, NOW),
      null,
      "an old reading has a score",
    );
    return { score };
  });

  check("Auto picks the computer with the most free power, and Prefer and Less often change it", () => {
    const mini = server("mini", "Mac mini");
    const laptop = server("laptop", "MacBook");
    const idleMini = facts(mini, "normal", metrics(10, 0.3, 8));
    const busyLaptop = facts(laptop, "normal", metrics(60, 0.7, 8));
    assert.equal(pickMachine([busyLaptop, idleMini], request, "laptop", NOW).pick?.serverId, "mini");
    assert.equal(
      pickMachine(
        [facts(laptop, "prefer", metrics(10, 0.3, 8)), facts(mini, "normal", metrics(10, 0.3, 8))],
        request,
        "mini",
        NOW,
      ).pick?.serverId,
      "laptop",
    );
    assert.equal(
      pickMachine(
        [facts(mini, "less", metrics(10, 0.3, 8)), facts(laptop, "normal", metrics(30, 0.4, 8))],
        request,
        "mini",
        NOW,
      ).pick?.serverId,
      "laptop",
    );
  });

  check("Auto skips offline, not joined, Manual only, and computers without the provider, model or account", () => {
    const ready = facts(server("ready", "Ready"), "normal", metrics(80, 0.8, 2));
    const rows = [
      facts(server("off", "Offline", { state: "offline" }), "prefer", metrics(0, 0.1, 64)),
      facts(server("joining", "Joining", { state: "connecting" }), "prefer", metrics(0, 0.1, 64)),
      facts(server("left", "Left", { role: null }), "prefer", metrics(0, 0.1, 64)),
      facts(server("manual", "Manual"), "manual", metrics(0, 0.1, 64)),
      facts(server("signed-out", "Signed out"), "prefer", metrics(0, 0.1, 64), NOW, status("sign-in-required")),
      facts(server("turned-off", "Turned off"), "prefer", metrics(0, 0.1, 64), NOW, status("available", { off: true })),
      facts(server("other-model", "Other model"), "prefer", metrics(0, 0.1, 64), NOW, status(), models("gpt-4")),
      ready,
    ];
    const result = pickMachine(rows, request, "ready", NOW);
    assert.equal(result.pick?.serverId, "ready");
    const reasons = Object.fromEntries(result.skipped.map((entry) => [entry.serverId, entry.reason]));
    assert.deepEqual(reasons, {
      off: "offline",
      joining: "offline",
      left: "not-joined",
      manual: "manual",
      "signed-out": "no-provider",
      "turned-off": "no-provider",
      "other-model": "no-model",
    });
    const withAccount = pickMachine(
      [
        facts(server("plain", "Plain"), "prefer", metrics(0, 0.1, 64)),
        facts(server("work", "Work"), "normal", metrics(70, 0.7, 2), NOW, status("available", { account: true })),
      ],
      { ...request, providerAccountId: ACCOUNT },
      "plain",
      NOW,
    );
    assert.equal(withAccount.pick?.serverId, "work");
    assert.deepEqual(withAccount.skipped, [{ serverId: "plain", name: "Plain", reason: "no-account" }]);
    return reasons;
  });

  check("Auto skips a computer whose owner does not share it with this member now", () => {
    const shared = facts(server("shared", "Shared"), "normal", metrics(80, 0.8, 2));
    const closed = { ...facts(server("closed", "Closed"), "prefer", metrics(0, 0.1, 64)), borrowable: false };
    const unknown = { ...facts(server("unknown", "Unknown"), "normal", metrics(90, 0.9, 2)), borrowable: null };
    const result = pickMachine([closed, shared, unknown], request, "shared", NOW);
    assert.equal(result.pick?.serverId, "shared");
    assert.deepEqual(
      result.skipped.find((entry) => entry.serverId === "closed"),
      { serverId: "closed", name: "Closed", reason: "not-shared" },
    );
    return { picked: result.pick?.serverId };
  });

  check("Auto falls back by preference when no computer sends its load, and says when none is ready", () => {
    const noLoad = pickMachine(
      [facts(server("a", "Studio"), "normal", null), facts(server("b", "Desk"), "prefer", null)],
      request,
      "a",
      NOW,
    );
    assert.equal(noLoad.pick?.serverId, "b");
    assert.equal(noLoad.pick?.why, "no-load");
    const busy = pickMachine(
      [
        facts(server("a", "Studio"), "normal", metrics(99, 0.5, 8)),
        facts(server("b", "Desk"), "normal", metrics(97, 0.5, 8)),
      ],
      request,
      "a",
      NOW,
    );
    assert.equal(busy.pick?.serverId, "a", "the busy fallback does not stay on the current computer");
    assert.equal(busy.pick?.why, "busy");
    const none = pickMachine([facts(server("a", "Studio", { state: "offline" }), "normal", null)], request, "a", NOW);
    assert.equal(none.pick, null);
    assert.equal(machinePickText(t, none), t("agent.setup.computerPickNone"));
    return { noLoad: machinePickText(t, noLoad), busy: machinePickText(t, busy) };
  });

  check("the member load route answers only the CPU, memory and GPU load", () => {
    const codec = MACHINE_LOAD_CODECS.get(MACHINE_LOAD_ROUTES.load);
    assert.ok(codec, "no codec for the member load route");
    const full = metrics(20, 0.5, 8, 33);
    const reading = machineLoadReading(full);
    assert.deepEqual(Object.keys(reading).sort(), [...MACHINE_LOAD_FIELDS].sort());
    assert.deepEqual(codec.response(200, full), reading, "the codec keeps a field that is not load");
    assert.deepEqual(decodeMachineLoadReading(reading), reading);
    assert.equal(machineLoadReading(metrics(20, 0.5, 8)).gpuPercent, null);
    assert.throws(() => decodeMachineLoadReading({ ...reading, cpuPercent: 140 }));
    assert.throws(() => codec.response(200, { ...reading, memoryTotalBytes: "a lot" }));
    return reading;
  });

  const memberHosts = new Map<string, { load: MachineLoadReading | null; shared: boolean | null }>([
    ["shared-member", { load: machineLoadReading(metrics(10, 0.25, 16, 5)), shared: true }],
    ["closed-member", { load: null, shared: false }],
    ["old-member", { load: null, shared: null }],
  ]);
  const memberPort: MachinePickPort = {
    getStatus: async () => status(),
    listModels: async () => models(MODEL),
    getMachineLoad: async (serverId) =>
      serverId === "local" ? machineLoadReading(metrics(85, 0.6, 8)) : (memberHosts.get(serverId)?.load ?? null),
    borrowable: async (summary) => memberHosts.get(summary.id)?.shared ?? null,
  };
  const memberRead = await readMachineFacts(
    [
      server("local", "This computer", { kind: "local", active: true, thisComputer: true }),
      server("shared-member", "Shared studio", { role: "member" }),
      server("closed-member", "Closed studio", { role: "member" }),
      server("old-member", "Old studio", { role: "member" }),
    ],
    (id) => (id === "closed-member" ? "prefer" : "normal"),
    memberPort,
  );
  const memberResult = pickMachine(memberRead, request, "local", Date.now());

  check("Auto picks a joined computer where the user is a member by its load", () => {
    assert.equal(memberResult.pick?.serverId, "shared-member");
    assert.equal(memberResult.pick?.why, "load");
    assert.equal(
      machinePickText(t, memberResult),
      t("agent.setup.computerPickLoadGpu", { name: "Shared studio", cpu: 10, memory: 25, gpu: 5 }),
    );
    const reasons = Object.fromEntries(memberResult.skipped.map((entry) => [entry.serverId, entry.reason]));
    assert.equal(reasons["closed-member"], "not-shared", "a computer that is not shared is not skipped");
    assert.equal(reasons["old-member"], "no-load", "an older server without the load is not a fallback");
    return { line: machinePickText(t, memberResult), skipped: memberResult.skipped };
  });

  const created: { serverId: string; input: CreateAgentInput }[] = [];
  const hosts = new Map<
    string,
    { status: AgentStatus; models: ClientAgentModelOption[]; metrics: () => Promise<MachineMetrics | null> }
  >([
    ["local", { status: status(), models: models(MODEL), metrics: async () => ({ ...real, cpuPercent: 90 }) }],
    ["mini", { status: status(), models: models(MODEL), metrics: async () => metrics(5, 0.2, 10, 12) }],
    ["member", { status: status(), models: models(MODEL), metrics: async () => null }],
    ["slow", { status: status(), models: models(MODEL), metrics: () => new Promise(() => undefined) }],
  ]);
  const port: MachinePickPort & { createAgent(input: CreateAgentInput, serverId: string): Promise<{ id: string }> } = {
    getStatus: async (serverId) => {
      const host = hosts.get(serverId);
      if (!host) throw new Error("unknown server");
      if (serverId === "slow") return new Promise(() => undefined);
      return host.status;
    },
    listModels: async (serverId) => hosts.get(serverId)?.models ?? [],
    getMachineLoad: async (serverId) => {
      const reading = await (hosts.get(serverId)?.metrics() ?? Promise.resolve(null));
      return reading && machineLoadReading(reading);
    },
    createAgent: async (input, serverId) => {
      created.push({ serverId, input });
      return { id: `agent-on-${serverId}` };
    },
  };
  const list = [
    server("local", "This computer", { kind: "local", active: true, thisComputer: true }),
    server("mini", "Mac mini"),
    server("member", "Family server", { role: "member" }),
    server("slow", "Slow server"),
    server("hidden", "Hidden server", { hidden: true }),
  ];
  const started = Date.now();
  const read = await readMachineFacts(list, (id) => (id === "member" ? "prefer" : "normal"), port);
  const result = pickMachine(read, request, "local", Date.now());
  const line = machinePickText(t, result);
  if (result.pick)
    await port.createAgent(
      {
        name: "Picker",
        description: "Test",
        avatarSeed: "seed",
        avatarHue: null,
        avatarColor: null,
        initialMessage: "Hello",
      },
      result.pick.serverId,
    );

  check("Auto creates the new agent on the picked computer and says why in one line", () => {
    assert.equal(result.pick?.serverId, "mini");
    assert.deepEqual(
      created.map((entry) => entry.serverId),
      ["mini"],
    );
    assert.equal(line, t("agent.setup.computerPickLoadGpu", { name: "Mac mini", cpu: 5, memory: 20, gpu: 12 }));
    assert.equal(line.includes("\n"), false);
    const reasons = Object.fromEntries(result.skipped.map((entry) => [entry.serverId, entry.reason]));
    assert.equal(reasons.slow, "offline", "a server that does not answer is not skipped");
    assert.equal(reasons.hidden, "not-joined", "a hidden server is not skipped");
    assert.equal(reasons.member, "no-load");
    assert.ok(Date.now() - started < 15_000, "a server that does not answer blocks the pick");
    return { line, skipped: result.skipped, ms: Date.now() - started };
  });

  report.passed = report.checks.every((entry) => entry.passed);
} catch (error) {
  report.error = error instanceof Error ? (error.stack ?? error.message) : String(error);
  process.exitCode = 1;
} finally {
  mkdirSync(OUT, { recursive: true });
  writeFileSync(join(OUT, "report.json"), `${JSON.stringify(report, null, 2)}\n`);
  await removeTestFolder(root);
  process.stdout.write(`${report.passed ? "PASS" : "FAIL"} ${join(OUT, "report.json")}\n`);
  if (report.error) process.stdout.write(`${report.error}\n`);
}
