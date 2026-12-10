// biome-ignore-all lint/plugin: JSON payloads cross the bridge as generic records.
// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: fixture data is plain JSON; the service stubs are partial.
/**
 * Records what the remote branches of the `agent` channels do for a joined server (RP-013 (c)): the real
 * `agentIpcHandlers` with a recording `remoteServers`, so the fixture holds each answer or error, and each request the
 * handler sent to the server's Team API. `crates/core/src/prefs/agent_remote.rs` replays it in Rust
 * (`RECORD_AGENT_REMOTE=1` writes the fixture; without it the test checks it).
 */
import { readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { sourceText } from "@codebot/i18n/source";
import { Effect } from "effect";
import { describe, expect, it, vi } from "vitest";

const { registrations } = vi.hoisted(() => ({
  registrations: new Map<string, (event: unknown, payload?: unknown) => unknown>(),
}));

vi.mock("electron", () => ({
  ipcMain: {
    handle(channel: string, listener: (event: unknown, payload?: unknown) => unknown) {
      registrations.set(channel, listener);
    },
  },
}));

import { agentIpcHandlers } from "../ipc/agent-handlers";
import { registerIpcGroup } from "../ipc/define-ipc-group";
import { RemoteProtocolError, RemoteRequestError } from "../remote-server-errors";
import { RemoteWorkflowError } from "../remote-service-effects";

const FIXTURE = join(__dirname, "..", "..", "..", "crates", "core", "tests", "fixtures", "agent-remote.json");
const EVENT = { senderFrame: { url: "codebot-app://app/index.html" }, sender: { id: 1 } };

interface Step {
  channel: string;
  params?: unknown;
}

/// The joined servers of a case: their capabilities, the Team API answer of each route (a `failure` is the host's
/// refusal), and the notification levels that the server client keeps.
interface Remote {
  servers: { id: string; capabilities: string[] }[];
  answers: Record<string, unknown>;
  failures?: Record<string, { status: number; message: string; code: string | null; reference: string | null }>;
  levels?: unknown;
}

interface Case {
  name: string;
  remote: Remote;
  steps: Step[];
}

function recordingServers(calls: unknown[], remote: Remote) {
  const find = (serverId: string) => remote.servers.find((server) => server.id === serverId);
  return {
    supportsCapability: (serverId: string, capability: string) =>
      find(serverId)?.capabilities.includes(capability) ?? false,
    notificationLevels: (serverId: string) =>
      Effect.sync(() => {
        calls.push({ notificationLevels: [serverId] });
        return remote.levels ?? null;
      }),
    setAgentNotificationLevel: (serverId: string, input: unknown) =>
      Effect.sync(() => {
        calls.push({ setAgentNotificationLevel: [serverId, input] });
        return remote.levels ?? null;
      }),
    request: <T>(serverId: string, path: string, decoder: (value: unknown) => T, init?: unknown) =>
      Effect.suspend(() => {
        calls.push({ request: [serverId, path, init ?? null] });
        const refusal = remote.failures?.[path];
        if (refusal)
          return Effect.fail(
            new RemoteWorkflowError({
              cause: new RemoteRequestError(refusal.status, refusal.message, refusal.code, refusal.reference),
            }),
          );
        return Effect.try({
          try: () => decoder(remote.answers[path]),
          catch: () =>
            new RemoteWorkflowError({
              cause: new RemoteProtocolError("protocol_error", sourceText("error.remote.unsafeData")),
            }),
        });
      }),
  };
}

function failure(error: unknown): { error: string; reference: string | null } {
  if (!(error instanceof Error)) return { error: String(error), reference: null };
  const reference = error.name.match(/^Error\[ref:(.+)\]$/u)?.[1] ?? null;
  return { error: error.message, reference };
}

/// The local services are never reached by a remote branch: any use fails the case.
const unused = new Proxy(
  {},
  {
    get(_target, name) {
      throw new Error(`a remote branch used the local ${String(name)}`);
    },
  },
);

async function runCase(spec: Case): Promise<unknown[]> {
  const calls: unknown[] = [];
  registrations.clear();
  registerIpcGroup(
    "agent",
    agentIpcHandlers({
      service: unused as never,
      sidebarLayout: unused as never,
      libraryFolders: unused as never,
      sidebarPins: unused as never,
      host: unused as never,
      remoteServers: recordingServers(calls, spec.remote) as never,
      skills: unused as never,
      messageLinks: unused as never,
      openExternal: async () => {},
      modelVisibility: unused as never,
      closeChatNotifications: () => {},
    }).agent,
  );
  const steps: unknown[] = [];
  for (const step of spec.steps) {
    const listener = registrations.get(step.channel);
    if (!listener) throw new Error(`no handler for ${step.channel}`);
    calls.length = 0;
    let outcome: Record<string, unknown>;
    try {
      outcome = { ok: (await listener(EVENT, step.params)) ?? null };
    } catch (error) {
      outcome = failure(error);
    }
    steps.push({ ...step, ...outcome, calls: structuredClone(calls) });
  }
  return steps;
}

const on = (serverId: string, payload?: unknown) => (payload === undefined ? { serverId } : { serverId, payload });

const ALL_CAPABILITIES = ["sidebar-folders-v1", "sidebar-pins-v1", "agent-hidden-v1"];

const LAYOUT = {
  revision: 3,
  sections: [
    { id: "s1", name: "Work" },
    { id: "s2", name: "Inner", parentId: "s1" },
  ],
  order: ["people", "s1", "s2", "unassigned"],
  agentAssignments: { a1: "s1" },
  agentOrder: ["a1", "a2"],
};
const PINS = {
  items: [
    { kind: "agent", id: "a1" },
    { kind: "channel", id: "c1" },
  ],
  updatedAt: "2026-01-01T00:00:00.000Z",
};
const HIDDEN = { agents: [{ agentId: "a2", hiddenAt: "2026-01-02T00:00:00Z" }] };
const LEVELS = { server: "all", agents: [{ agentId: "a1", level: "mentions" }] };

const GOOD_ANSWERS: Record<string, unknown> = {
  "/v1/sidebar-layout": LAYOUT,
  "/v1/sidebar-layout/actions": LAYOUT,
  "/v1/sidebar-folders": LAYOUT,
  "/v1/sidebar-folders/actions": LAYOUT,
  "/v1/sidebar-pins": PINS,
  "/v1/sidebar-pins/set": { ...PINS, updatedAt: null },
  "/v1/sidebar-pins/seed": PINS,
  "/v1/hidden-agents": HIDDEN,
  "/v1/hidden-agents/set": HIDDEN,
};

const BAD_ANSWERS: Record<string, unknown> = {
  "/v1/sidebar-layout": { ...LAYOUT, order: ["s1", "s2"] },
  "/v1/sidebar-layout/actions": { ...LAYOUT, revision: -1 },
  "/v1/sidebar-folders": {
    ...LAYOUT,
    sections: [
      { id: "s1", name: "A" },
      { id: "s1", name: "B" },
    ],
  },
  "/v1/sidebar-folders/actions": { ...LAYOUT, agentOrder: ["a1", "a1"] },
  "/v1/sidebar-pins": { items: [{ kind: "agent", id: "a1", extra: 1 }], updatedAt: null },
  "/v1/sidebar-pins/set": { items: [], updatedAt: "not a date" },
  "/v1/sidebar-pins/seed": {
    items: [
      { kind: "agent", id: "a1" },
      { kind: "agent", id: "a1" },
    ],
    updatedAt: null,
  },
  "/v1/hidden-agents": { agents: [{ agentId: "a2" }] },
  "/v1/hidden-agents/set": {
    agents: [
      { agentId: "a2", hiddenAt: "2026-01-02T00:00:00Z" },
      { agentId: "a2", hiddenAt: "2026-01-03T00:00:00Z" },
    ],
  },
};

/// One call of each channel with a remote branch, for the server `serverId`.
const REMOTE_STEPS = (serverId: string): Step[] =>
  [
    ["agent:get-sidebar-layout", undefined],
    ["agent:mutate-sidebar-layout", { type: "create", name: "New", agentId: "a1" }],
    ["agent:mutate-sidebar-layout", { type: "create", name: "Sub", parentId: "s1", extra: 1 }],
    ["agent:mutate-sidebar-layout", { type: "nest", sectionId: "s2", parentId: null, beforeSectionId: "s1" }],
    ["agent:mutate-sidebar-layout", { type: "move", sectionId: "s1", direction: "down", steps: 2 }],
    ["agent:mutate-sidebar-layout", { type: "move-agent", agentId: "a1", sectionId: null, beforeAgentId: null }],
    ["agent:sidebar-pins:get", undefined],
    ["agent:sidebar-pins:set", { items: [{ kind: "channel", id: "c1" }] }],
    ["agent:sidebar-pins:seed", { items: [] }],
    ["agent:hidden:list", undefined],
    ["agent:hidden:set", { agentId: "a2", hidden: true }],
    ["agent:notification-levels:list", undefined],
    ["agent:notification-levels:set", { agentId: "a1", level: null }],
  ].map(([channel, payload]) => ({ channel: channel as string, params: on(serverId, payload) }));

const cases: Case[] = [
  {
    name: "joined servers",
    remote: {
      servers: [
        { id: "team", capabilities: ALL_CAPABILITIES },
        { id: "old", capabilities: [] },
      ],
      answers: GOOD_ANSWERS,
      levels: LEVELS,
    },
    steps: [
      ...REMOTE_STEPS("team"),
      ...REMOTE_STEPS("old"),
      // The payload decoder comes before the server.
      { channel: "agent:mutate-sidebar-layout", params: on("team", { type: "spin" }) },
      { channel: "agent:mutate-sidebar-layout", params: on("old", { type: "rename", sectionId: "s1" }) },
      { channel: "agent:sidebar-pins:set", params: on("team", { items: [{ kind: "person", id: "x" }] }) },
      { channel: "agent:sidebar-pins:set", params: on("team", { items: [], more: 1 }) },
      { channel: "agent:hidden:set", params: on("team", { agentId: "a2", hidden: "yes" }) },
      { channel: "agent:notification-levels:set", params: on("team", { agentId: "a1", level: "loud" }) },
      { channel: "agent:hidden:list", params: on(" ") },
      { channel: "agent:hidden:list", params: "team" },
    ],
  },
  {
    name: "joined server answers that are refused",
    remote: {
      servers: [{ id: "team", capabilities: ALL_CAPABILITIES }],
      answers: BAD_ANSWERS,
      levels: LEVELS,
      failures: {
        "/v1/hidden-agents/set": {
          status: 403,
          message: "Only the owner can hide.",
          code: "forbidden",
          reference: null,
        },
      },
    },
    steps: REMOTE_STEPS("team"),
  },
  {
    name: "joined server without folders",
    remote: { servers: [{ id: "old", capabilities: [] }], answers: BAD_ANSWERS },
    steps: REMOTE_STEPS("old"),
  },
];

describe("agent remote parity fixture", () => {
  it("matches what the TypeScript handlers do", async () => {
    const recorded: Record<string, unknown> = {};
    for (const spec of cases) recorded[spec.name] = { remote: spec.remote, steps: await runCase(spec) };
    const text = `${JSON.stringify(recorded, null, 1)}\n`;
    if (process.env.RECORD_AGENT_REMOTE === "1") writeFileSync(FIXTURE, text);
    expect(JSON.parse(readFileSync(FIXTURE, "utf8"))).toEqual(JSON.parse(text));
  });
});
