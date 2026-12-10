// @vitest-environment node
// Parity cases of the `agentAdmin`, `replies` and `agentInstructions` channels for the Rust core (`crates/core/src/prefs`):
// the REAL handlers (agent-admin-handlers.ts, reply-handlers.ts, agent-instructions-handlers.ts) with their REAL stores
// and services on temporary folders, and a recording agent service. Each step records the result or the renderer's
// error text, the agent service calls, the events, the revealed paths and the files. `RECORD_PREFS=1` writes
// `crates/core/tests/fixtures/prefs.json`; otherwise the test checks that the TypeScript side still gives the fixture.
// The Rust side replays it (`crates/core/src/prefs/tests.rs`).
import { chmodSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, realpathSync, rmSync, statSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { Effect } from "effect";
import { describe, expect, it, vi } from "vitest";

const { registrations, revealed } = vi.hoisted(() => ({
  registrations: new Map<string, (event: unknown, payload?: unknown) => unknown>(),
  revealed: [] as string[],
}));

vi.mock("electron", () => ({
  ipcMain: {
    handle(channel: string, listener: (event: unknown, payload?: unknown) => unknown) {
      registrations.set(channel, listener);
    },
  },
  shell: {
    showItemInFolder(path: string) {
      revealed.push(path);
    },
  },
}));

import { runCauseEffect } from "../../backend/effect-boundary";
import { createAgentAdminSettings } from "../agent-admin-settings";
import { createAgentDefaultsPreferenceStore } from "../agent-defaults-preference-store";
import { createAgentDefaultsSettings } from "../agent-defaults-settings";
import { createAgentHostSettings } from "../agent-host-settings";
import { createAgentInstructionsFiles } from "../agent-instructions-files";
import { ApprovalAutomation, readApprovalAutomation } from "../approval-automation-store";
import { BusyMessageModePreferenceStore } from "../busy-message-mode-preference-store";
import { agentAdminIpcHandlers } from "../ipc/agent-admin-handlers";
import { agentInstructionsIpcHandlers } from "../ipc/agent-instructions-handlers";
import { registerIpcGroup } from "../ipc/define-ipc-group";
import { replyIpcHandlers } from "../ipc/reply-handlers";
import { ReplyRulePreferenceStore } from "../reply-rule-preference-store";
import { createWorkingStylePreferenceStore } from "../working-style-preference-store";

const FIXTURE = join(__dirname, "..", "..", "..", "crates", "core", "tests", "fixtures", "prefs.json");
const EVENT = { senderFrame: { url: "codebot-app://app/index.html" }, sender: { id: 1 } };

type Agent = Record<string, unknown> & { id: string };

interface Step {
  channel: string;
  params?: unknown;
  /// Turns the agent's `updateAgent` into a failure with this message and reference.
  refuse?: { agentId: string; message: string; reference: string | null };
  /// Files to write before the step (relative to the case folder), `null` to remove.
  write?: Record<string, string | null>;
  mode?: Record<string, number>;
}

interface Case {
  name: string;
  agents: Agent[];
  files?: Record<string, string>;
  workspaces?: Record<string, Record<string, string>>;
  steps: Step[];
}

class RecordingAgents {
  calls: unknown[] = [];
  refused = new Map<string, Error>();
  steps = new Map<string, unknown[]>();
  constructor(public agents: Agent[]) {}
  listAgents() {
    return this.agents.map((agent) => ({ ...agent }));
  }
  listModels() {
    return [];
  }
  updateAgent(input: Record<string, unknown>) {
    return Effect.suspend(() => {
      this.calls.push({ updateAgent: input });
      const refused = this.refused.get(String(input.agentId));
      if (refused) return Effect.fail({ cause: refused });
      const agent = this.agents.find((candidate) => candidate.id === input.agentId);
      if (!agent) return Effect.fail({ cause: new Error("Agent not found.") });
      for (const [key, value] of Object.entries(input)) if (key !== "agentId") agent[key] = value;
      return Effect.succeed({ ...agent });
    });
  }
  agentDefaultsChanged(previous: unknown) {
    this.calls.push({ agentDefaultsChanged: previous });
  }
  notifyAgentsChanged() {
    this.calls.push("notifyAgentsChanged");
  }
  instructionsSaving(agentId: string, text: string) {
    this.calls.push({ instructionsSaving: [agentId, text] });
    return (written: boolean) => {
      this.calls.push({ instructionsSaved: written });
    };
  }
  readTurnStepDetails(agentId: string, turnId: string) {
    this.calls.push({ readTurnStepDetails: [agentId, turnId] });
    return { turnId, steps: [{ stepId: "s1", input: `${agentId}:${turnId}` }] };
  }
}

function snapshot(root: string): Record<string, unknown> {
  const files: Record<string, unknown> = {};
  const walk = (folder: string, prefix: string) => {
    for (const name of readdirSync(folder).sort()) {
      const path = join(folder, name);
      const relative = prefix ? `${prefix}/${name}` : name;
      const stat = statSync(path);
      if (stat.isDirectory()) walk(path, relative);
      else files[relative] = { text: readFileSync(path, "utf8"), mode: stat.mode & 0o777 };
    }
  };
  walk(root, "");
  return files;
}

function failure(error: unknown): { error: string; reference: string | null } {
  if (!(error instanceof Error)) return { error: String(error), reference: null };
  const reference = error.name.match(/^Error\[ref:(.+)\]$/u)?.[1] ?? null;
  return { error: error.message, reference };
}

async function runCase(spec: Case): Promise<unknown[]> {
  const root = realpathSync(mkdtempSync(join(tmpdir(), "prefs-parity-")));
  const data = join(root, "data");
  mkdirSync(data);
  for (const [name, text] of Object.entries(spec.files ?? {})) writeFileSync(join(data, name), text);
  for (const [workspace, files] of Object.entries(spec.workspaces ?? {})) {
    mkdirSync(join(root, workspace), { recursive: true });
    for (const [name, text] of Object.entries(files)) writeFileSync(join(root, workspace, name), text);
  }
  const agents = new RecordingAgents(
    spec.agents.map((agent) =>
      typeof agent.workspacePath === "string" ? { ...agent, workspacePath: join(root, agent.workspacePath) } : agent,
    ),
  );
  const events: unknown[] = [];
  const replyRule = new ReplyRulePreferenceStore(join(data, "codebot-reply-rule-v1.json"));
  await runCauseEffect(replyRule.load());
  const workingStyle = createWorkingStylePreferenceStore(join(data, "codebot-working-style-v1.json"));
  await runCauseEffect(workingStyle.load());
  const busyMessageMode = new BusyMessageModePreferenceStore(join(data, "codebot-busy-message-mode-v1.json"));
  await runCauseEffect(busyMessageMode.load());
  const agentDefaults = createAgentDefaultsPreferenceStore(join(data, "codebot-agent-defaults-v1.json"));
  await runCauseEffect(agentDefaults.load());
  const approvalFile = join(data, "codebot-approval-automation-v3.json");
  const approvalAutomation = new ApprovalAutomation({
    path: approvalFile,
    initial: await runCauseEffect(
      readApprovalAutomation(
        approvalFile,
        agents.listAgents().map((agent) => agent.id),
        ["codebot-approval-automation-v2.json", "codebot-approval-automation-v1.json"].map((file) => join(data, file)),
      ),
    ),
    knownAgentIds: () => agents.listAgents().map((agent) => agent.id),
  });
  approvalAutomation.subscribe(() => agents.notifyAgentsChanged());
  approvalAutomation.subscribe((preference) => events.push(["app:approval-automation", preference]));
  const service = agents as never;
  const remoteServers = {
    supportsCapability: () => false,
    browserComputerSharing: () => null,
    setBrowserComputerSharing: () => Effect.void,
    request: () => Effect.die("no remote server"),
    list: () => [],
  } as never;
  const unused = new Proxy({}, { get: () => () => Effect.die("not part of these cases") }) as never;
  registrations.clear();
  registerIpcGroup("replies", replyIpcHandlers({ replyRule, workingStyle, service, remoteServers }).replies);
  registerIpcGroup(
    "agentAdmin",
    agentAdminIpcHandlers({
      settings: createAgentAdminSettings({ agents: service, approvalAutomation }),
      hostSettings: createAgentHostSettings({ agents: service, busyMessageMode, agentDefaults }),
      defaultsSettings: createAgentDefaultsSettings({ agents: service, agentDefaults, busyMessageMode }),
      browserProfiles: unused,
      skills: unused,
      marketplaceAgents: unused,
      agentTemplates: unused,
      remoteServers,
    }).agentAdmin,
  );
  registerIpcGroup(
    "agentInstructions",
    agentInstructionsIpcHandlers({ files: createAgentInstructionsFiles(service), remoteServers }).agentInstructions,
  );
  const steps: unknown[] = [];
  for (const step of spec.steps) {
    for (const [name, text] of Object.entries(step.write ?? {})) {
      const path = join(root, name);
      if (text === null) rmSync(path, { recursive: true, force: true });
      else {
        mkdirSync(join(path, ".."), { recursive: true });
        writeFileSync(path, text);
      }
    }
    for (const [name, mode] of Object.entries(step.mode ?? {})) chmodSync(join(root, name), mode);
    agents.refused.clear();
    if (step.refuse)
      agents.refused.set(
        step.refuse.agentId,
        Object.assign(new Error(step.refuse.message), step.refuse.reference ? { reference: step.refuse.reference } : {}),
      );
    agents.calls = [];
    events.length = 0;
    revealed.length = 0;
    const listener = registrations.get(step.channel);
    if (!listener) throw new Error(`no handler for ${step.channel}`);
    let outcome: Record<string, unknown>;
    try {
      outcome = { ok: (await listener(EVENT, step.params)) ?? null };
    } catch (error) {
      outcome = failure(error);
    }
    steps.push({
      ...step,
      ...outcome,
      calls: agents.calls,
      events: [...events],
      revealed: revealed.map((path) => path.replace(root, "<root>")),
      files: snapshot(root),
    });
  }
  rmSync(root, { recursive: true, force: true });
  return JSON.parse(JSON.stringify(steps).replaceAll(root, "<root>"));
}

const scoped = (payload?: unknown) => (payload === undefined ? { serverId: "local" } : { serverId: "local", payload });

const PLAIN: Agent = { id: "a1", name: "Ada" };
const SET: Agent = {
  id: "a2",
  name: "Bo",
  computerUse: false,
  allowAutomation: true,
  allowNewChat: true,
  quickAcknowledgement: false,
  busyMessageMode: "queue",
  backupModels: { automatic: true, order: [{ provider: "codex", model: "gpt-5" }] },
  usageLimitReturn: { provider: "claude", model: "opus", reasoningEffort: "high" },
  memory: false,
  fastMode: true,
  access: "workspace",
};

const cases: Case[] = [
  {
    name: "reply rule",
    agents: [],
    steps: [
      { channel: "replies:get-rule", params: scoped() },
      { channel: "replies:set-rule", params: scoped({ rule: "  Be brief.\n " }) },
      { channel: "replies:get-rule", params: scoped() },
      { channel: "replies:set-rule", params: scoped({ rule: `  ${"x".repeat(1998)}é` }) },
      { channel: "replies:set-rule", params: scoped({ rule: "x".repeat(2001) }) },
      { channel: "replies:set-rule", params: scoped({ rule: 5 }) },
      { channel: "replies:set-rule", params: scoped("text") },
      { channel: "replies:set-rule", params: scoped({ rule: null, other: 1 }) },
      { channel: "replies:set-rule", params: "x" },
      { channel: "replies:set-rule", params: { payload: { rule: null } } },
      { channel: "replies:set-rule", params: { serverId: "  ", payload: { rule: null } } },
      { channel: "replies:set-rule", params: { serverId: "s".repeat(129), payload: { rule: null } } },
      { channel: "replies:get-rule", params: null },
    ],
  },
  {
    name: "reply rule files",
    agents: [],
    files: { "codebot-reply-rule-v1.json": '{"version":1,"rule":"  kept as it is  ","extra":true}' },
    steps: [{ channel: "replies:get-rule", params: scoped() }],
  },
  {
    name: "reply rule of another version",
    agents: [],
    files: { "codebot-reply-rule-v1.json": '{"version":2,"rule":"x"}' },
    steps: [{ channel: "replies:get-rule", params: scoped() }],
  },
  {
    name: "damaged reply rule",
    agents: [],
    files: { "codebot-reply-rule-v1.json": '{"version":1,' },
    steps: [
      { channel: "replies:get-rule", params: scoped() },
      { channel: "replies:set-rule", params: scoped({ rule: "after" }) },
    ],
  },
  {
    name: "working style",
    agents: [],
    files: { "codebot-working-style-v1.json": '{"version":1,"style":"Plan first."}' },
    steps: [
      { channel: "replies:get-working-style", params: scoped() },
      { channel: "replies:set-working-style", params: scoped({ style: "\t Ship small steps.  " }) },
      { channel: "replies:set-working-style", params: scoped({ style: "y".repeat(8001) }) },
      { channel: "replies:set-working-style", params: scoped({}) },
      { channel: "replies:set-working-style", params: scoped({ style: null }) },
      { channel: "replies:get-working-style", params: scoped() },
    ],
  },
  {
    name: "working style too long in the file",
    agents: [],
    files: { "codebot-working-style-v1.json": JSON.stringify({ version: 1, style: "z".repeat(8001) }) },
    steps: [{ channel: "replies:get-working-style", params: scoped() }],
  },
  {
    name: "turn steps",
    agents: [PLAIN],
    steps: [
      { channel: "replies:read-turn-steps", params: scoped({ agentId: "a1", turnId: "t1" }) },
      { channel: "replies:read-turn-steps", params: scoped("t1") },
      { channel: "replies:read-turn-steps", params: scoped({ turnId: "t1" }) },
      { channel: "replies:read-turn-steps", params: scoped({ agentId: "a1", turnId: "t".repeat(129) }) },
      { channel: "replies:read-turn-steps", params: scoped({ agentId: "a1", turnId: " " }) },
    ],
  },
  {
    name: "host settings",
    agents: [PLAIN, SET],
    steps: [
      { channel: "agent:admin:get-host-settings", params: scoped("a1") },
      { channel: "agent:admin:get-host-settings", params: scoped("a2") },
      { channel: "agent:admin:get-host-settings", params: scoped("zz") },
      { channel: "agent:admin:get-host-settings", params: scoped(" ") },
      { channel: "agent:admin:get-host-settings", params: scoped("i".repeat(129)) },
      { channel: "agent:admin:update-host-settings", params: scoped({ agentId: "a1", computerUse: false, busyMessageMode: null }) },
      { channel: "agent:admin:update-host-settings", params: scoped({ agentId: "a1", allowAutomation: true, busyMessageMode: "queue" }) },
      { channel: "agent:admin:update-host-settings", params: scoped({ agentId: "a1" }) },
      { channel: "agent:admin:update-host-settings", params: scoped({ agentId: "a1", busyMessageMode: "fast" }) },
      { channel: "agent:admin:update-host-settings", params: scoped({ agentId: "zz", computerUse: true }) },
      {
        channel: "agent:admin:update-host-settings",
        params: scoped({ agentId: "a2", computerUse: true }),
        refuse: { agentId: "a2", message: "EACCES: permission denied, open '/x/agents.json'", reference: "errno/EACCES" },
      },
      {
        channel: "agent:admin:update-host-settings",
        params: scoped({ agentId: "a2", computerUse: true }),
        refuse: { agentId: "a2", message: "The agent is busy.", reference: null },
      },
      { channel: "agent:admin:get-backup-models", params: scoped("a1") },
      { channel: "agent:admin:get-backup-models", params: scoped("a2") },
      {
        channel: "agent:admin:update-backup-models",
        params: scoped({
          agentId: "a1",
          backupModels: { automatic: false, order: [{ provider: "claude", model: "sonnet", providerAccountId: "default", extra: 1 }] },
        }),
      },
      { channel: "agent:admin:update-backup-models", params: scoped({ agentId: "a1", backupModels: null }) },
      { channel: "agent:admin:update-backup-models", params: scoped({ agentId: "a1" }) },
      { channel: "agent:admin:update-backup-models", params: scoped({ agentId: "a1", backupModels: { automatic: true, order: [{ provider: "nope", model: "m" }] } }) },
      { channel: "agent:admin:get-new-chat", params: scoped("a1") },
      { channel: "agent:admin:update-new-chat", params: scoped({ agentId: "a1", allowNewChat: true }) },
      { channel: "agent:admin:update-new-chat", params: scoped({ agentId: "a1", allowNewChat: "yes" }) },
      { channel: "agent:admin:get-plan-card", params: scoped("a2") },
      { channel: "agent:admin:update-plan-card", params: scoped({ agentId: "a2", quickAcknowledgement: true }) },
      { channel: "agent:admin:update-plan-card", params: scoped({ agentId: 7, quickAcknowledgement: true }) },
      { channel: "agent:admin:get-builtin-memory", params: scoped("a1") },
      { channel: "agent:admin:get-builtin-memory", params: scoped("a2") },
      { channel: "agent:admin:update-builtin-memory", params: scoped({ agentId: "a2", memory: true }) },
      { channel: "agent:admin:update-builtin-memory", params: scoped({ agentId: "a2" }) },
      { channel: "agent:admin:get-fast-mode", params: scoped("a1") },
      { channel: "agent:admin:get-fast-mode", params: scoped("a2") },
      { channel: "agent:admin:update-fast-mode", params: scoped({ agentId: "a1", fastMode: true, ultrafast: true }) },
      { channel: "agent:admin:update-fast-mode", params: scoped({ agentId: "a1", fastMode: false, ultrafast: true }) },
      { channel: "agent:admin:update-fast-mode", params: scoped({ agentId: "a1", fastMode: true, ultrafast: false }) },
      { channel: "agent:admin:update-fast-mode", params: scoped({ agentId: "a1", fastMode: true, ultrafast: 1 }) },
    ],
  },
  {
    name: "host settings with saved defaults",
    agents: [PLAIN],
    files: {
      "codebot-agent-defaults-v1.json": '{"version":1,"allowAutomation":true,"allowNewChat":true,"quickAcknowledgement":true}',
      "codebot-busy-message-mode-v1.json": '{"version":1,"mode":"queue"}',
    },
    steps: [
      { channel: "agent:admin:get-host-settings", params: scoped("a1") },
      { channel: "agent:admin:get-new-chat", params: scoped("a1") },
      { channel: "agent:admin:get-plan-card", params: scoped("a1") },
    ],
  },
  {
    name: "admin settings",
    agents: [PLAIN, SET],
    steps: [
      { channel: "agent:admin:get-settings", params: scoped("a1") },
      { channel: "agent:admin:get-settings", params: scoped("a2") },
      { channel: "agent:admin:update-settings", params: scoped({ agentId: "a1", autoApprove: false }) },
      { channel: "agent:admin:update-settings", params: scoped({ agentId: "a1", access: "workspace", autoApprove: true }) },
      { channel: "agent:admin:update-settings", params: scoped({ agentId: "a2", access: "full", autoApprove: false }) },
      { channel: "agent:admin:update-settings", params: scoped({ agentId: "a2", access: "full" }) },
      { channel: "agent:admin:update-settings", params: scoped({ agentId: "a2" }) },
      { channel: "agent:admin:update-settings", params: scoped({ agentId: "a2", access: "all" }) },
      { channel: "agent:admin:update-settings", params: scoped({ agentId: "zz", autoApprove: true }) },
      {
        channel: "agent:admin:update-settings",
        params: scoped({ agentId: "a1", access: "full", autoApprove: true }),
        refuse: { agentId: "a1", message: "EBUSY: resource busy or locked, rename '/x'", reference: "errno/EBUSY" },
      },
      { channel: "agent:admin:get-settings", params: scoped("a1") },
    ],
  },
  {
    name: "approvals of the first version",
    agents: [PLAIN, SET, { id: "a3", name: "Cy" }],
    files: { "codebot-approval-automation-v1.json": '{"version":1,"turbo":false,"autoApproveAgentIds":["a2","gone"]}' },
    steps: [
      { channel: "agent:admin:get-settings", params: scoped("a1") },
      { channel: "agent:admin:get-settings", params: scoped("a2") },
      { channel: "agent:admin:update-settings", params: scoped({ agentId: "a3", autoApprove: true }) },
    ],
  },
  {
    name: "approvals with turbo",
    agents: [PLAIN],
    files: { "codebot-approval-automation-v2.json": '{"version":2,"turbo":true,"defaultAutoApprove":false,"autoApproveOverrides":{"a1":false}}' },
    steps: [{ channel: "agent:admin:get-settings", params: scoped("a1") }],
  },
  {
    name: "damaged approvals",
    agents: [PLAIN],
    files: { "codebot-approval-automation-v3.json": "{" },
    steps: [
      { channel: "agent:admin:get-settings", params: scoped("a1") },
      { channel: "agent:admin:update-settings", params: scoped({ agentId: "a1", autoApprove: true }) },
    ],
  },
  {
    name: "agent defaults",
    agents: [PLAIN, SET],
    steps: [
      { channel: "agent:admin:get-agent-defaults", params: scoped() },
      { channel: "agent:admin:update-agent-defaults", params: scoped({}) },
      { channel: "agent:admin:update-agent-defaults", params: scoped({ busyMessageMode: "steer", allowNewChat: false }) },
      { channel: "agent:admin:update-agent-defaults", params: scoped({ allowNewChat: true, planStartAfterMs: 5000 }) },
      { channel: "agent:admin:update-agent-defaults", params: scoped({ busyMessageMode: "queue" }) },
      { channel: "agent:admin:update-agent-defaults", params: scoped({ planStartAfterMs: null, automationRunsPerHour: 10000, commitCoAuthor: false }) },
      { channel: "agent:admin:update-agent-defaults", params: scoped({ planStartAfterMs: 5500 }) },
      { channel: "agent:admin:update-agent-defaults", params: scoped({ automationRunsPerHour: 0 }) },
      { channel: "agent:admin:update-agent-defaults", params: scoped({ allowAutomation: 1 }) },
      { channel: "agent:admin:update-agent-defaults", params: scoped({ busyMessageMode: null }) },
      { channel: "agent:admin:update-agent-defaults", params: scoped([]) },
      { channel: "agent:admin:set-agent-default-choice", params: scoped({ agentIds: ["a1", "a2"], setting: "busyMessageMode", choice: "on" }) },
      { channel: "agent:admin:set-agent-default-choice", params: scoped({ agentIds: ["a2"], setting: "allowAutomation", choice: "default" }) },
      { channel: "agent:admin:set-agent-default-choice", params: scoped({ agentIds: ["a1"], setting: "quickAcknowledgement", choice: "off" }) },
      { channel: "agent:admin:set-agent-default-choice", params: scoped({ agentIds: ["a1"], setting: "busyMessageMode", choice: "off" }) },
      { channel: "agent:admin:set-agent-default-choice", params: scoped({ agentIds: ["a1", "zz"], setting: "allowNewChat", choice: "on" }) },
      { channel: "agent:admin:set-agent-default-choice", params: scoped({ agentIds: [], setting: "allowNewChat", choice: "on" }) },
      { channel: "agent:admin:set-agent-default-choice", params: scoped({ agentIds: ["a1"], setting: "memory", choice: "on" }) },
      { channel: "agent:admin:set-agent-default-choice", params: scoped({ agentIds: "a1", setting: "allowNewChat", choice: "on" }) },
      { channel: "agent:admin:get-agent-defaults", params: scoped() },
    ],
  },
  {
    name: "agent defaults from damaged files",
    agents: [PLAIN],
    files: {
      "codebot-agent-defaults-v1.json": '{"version":1,"allowNewChat":"yes","planStartAfterMs":5000,"automationRunsPerHour":0}',
      "codebot-busy-message-mode-v1.json": "not json",
    },
    steps: [
      { channel: "agent:admin:get-agent-defaults", params: scoped() },
      { channel: "agent:admin:update-agent-defaults", params: scoped({ busyMessageMode: "steer", commitCoAuthor: true }) },
      { channel: "agent:admin:update-agent-defaults", params: scoped({ busyMessageMode: "queue" }) },
    ],
  },
  {
    name: "computer sharing",
    agents: [],
    steps: [
      { channel: "agent:admin:get-browser-computer-sharing", params: scoped() },
      { channel: "agent:admin:set-browser-computer-sharing", params: scoped({ sharing: true }) },
      { channel: "agent:admin:set-browser-computer-sharing", params: scoped({ sharing: "on" }) },
      { channel: "agent:admin:set-browser-computer-sharing", params: { serverId: 3 } },
    ],
  },
  {
    name: "instructions",
    agents: [
      { id: "a1", name: "Ada", workspacePath: "ws1" },
      { id: "a2", name: "Bo", workspacePath: "ws2" },
      { id: "a3", name: "Cy", workspacePath: "missing" },
    ],
    workspaces: { ws1: {}, ws2: { "CLAUDE.md": "Old rules." } },
    steps: [
      { channel: "agent:instructions:read", params: scoped("a1") },
      { channel: "agent:instructions:save", params: scoped({ agentId: "a1", text: "# Rules\n", expected: "" }) },
      { channel: "agent:instructions:read", params: scoped("a1") },
      { channel: "agent:instructions:save", params: scoped({ agentId: "a1", text: "two", expected: "" }) },
      { channel: "agent:instructions:read", params: scoped("a2") },
      { channel: "agent:instructions:save", params: scoped({ agentId: "a2", text: "New rules.", expected: "Old rules." }), mode: { "ws2/CLAUDE.md": 0o640 } },
      { channel: "agent:instructions:reveal", params: "a2" },
      { channel: "agent:instructions:reveal", params: "a3" },
      { channel: "agent:instructions:reveal", params: scoped("a2") },
      { channel: "agent:instructions:read", params: scoped("a3") },
      { channel: "agent:instructions:save", params: scoped({ agentId: "a3", text: "x", expected: "" }) },
      { channel: "agent:instructions:read", params: scoped("zz") },
      { channel: "agent:instructions:save", params: scoped({ agentId: "zz", text: "x", expected: "" }) },
      { channel: "agent:instructions:reveal", params: "zz" },
      { channel: "agent:instructions:save", params: scoped({ agentId: "a1", text: "t".repeat(32001), expected: "" }) },
      { channel: "agent:instructions:save", params: scoped({ agentId: "a1", text: "x" }) },
      { channel: "agent:instructions:read", params: scoped("a1"), write: { "ws1/AGENTS.md": "x".repeat(256001) } },
      { channel: "agent:instructions:read", params: scoped("a1"), write: { "ws1/AGENTS.md": "été 😀" } },
      { channel: "agent:instructions:read", params: scoped("a1"), write: { "ws1/AGENTS.md": null, "ws1/CLAUDE.md/inner.md": "dir" } },
    ],
  },
];

describe("prefs parity fixture", () => {
  it("matches what the TypeScript handlers do", async () => {
    const recorded: Record<string, unknown> = {};
    for (const spec of cases) recorded[spec.name] = { agents: spec.agents, files: spec.files ?? {}, workspaces: spec.workspaces ?? {}, steps: await runCase(spec) };
    const text = `${JSON.stringify(recorded, null, 1)}\n`;
    if (process.env.RECORD_PREFS === "1") writeFileSync(FIXTURE, text);
    expect(JSON.parse(readFileSync(FIXTURE, "utf8"))).toEqual(JSON.parse(text));
  });
});
