// biome-ignore-all lint: recorder cases, run by hand with bun (record-host-admin.ts).
// The cases of the hostAdmin recorder. Each case starts with its files in an empty data folder and the state of the
// fakes, then calls the channels in order. `tests/parity.rs` replays the recorded file with the same inputs.

export interface FailureSpec {
  __error: { message: string; reference?: string | null };
}

export interface State {
  systemTimezone: string;
  agents: { id: string; name: string }[];
  models: { provider: string; id: string; name: string }[];
  providers: { id: string; accounts?: { id: string }[] }[];
  teamServerId: string | null;
  members: { id: string; username: string; name: string | null; role: string; disabled?: boolean; createdAt: string }[];
  apiOnline: boolean;
  currentSignalHome: string | null;
  signalHomes: { id: string; url: string }[] | FailureSpec;
  signalFetchStatus: number;
  servers: Record<string, unknown>[];
  capabilities: Record<string, string[]>;
  answers: Record<string, unknown>;
  refreshIdentity: unknown;
  applyAppearance: unknown;
  hostStatus: unknown;
  rotateKeyError: { message: string; reference?: string | null } | null;
  voice: { statuses: unknown[]; settings: { modelId: string; language: string } };
  secrets: Record<string, string>;
  secretsFailure: "too-large" | null;
  addedInstance: string | FailureSpec;
}

export interface Step {
  channel: string;
  params: unknown;
}

export interface Case {
  name: string;
  files?: Record<string, string>;
  readOnly?: boolean;
  state: State;
  steps: Step[];
}

const REMOTE = "srv-1";

const LOCAL_SUMMARY = {
  notificationsMuted: false,
  notificationsMutedUntil: null,
  notificationLevel: "all",
  id: "local",
  name: "Local",
  kind: "local",
  state: "online",
  apiUrl: null,
  remoteDesktopAvailable: false,
  logoUrl: null,
  role: "owner",
  active: true,
};

const REMOTE_SUMMARY = {
  ...LOCAL_SUMMARY,
  id: REMOTE,
  name: "Studio",
  kind: "remote",
  apiUrl: "https://studio.example.test",
  role: "admin",
  active: false,
};

const OWNER = {
  id: "member-owner",
  username: "owner",
  name: "Olive Owner",
  role: "owner",
  createdAt: "2026-01-01T00:00:00.000Z",
};
const ADMIN = { id: "member-admin", username: "adam", name: " ", role: "admin", createdAt: "2026-02-01T00:00:00.000Z" };
const MEMBER = { id: "member-1", username: "mia", name: "Mia", role: "member", createdAt: "2026-03-01T00:00:00.000Z" };
const GONE = {
  id: "member-gone",
  username: "gus",
  name: null,
  role: "admin",
  disabled: true,
  createdAt: "2026-03-02T00:00:00.000Z",
};

const BASE: State = {
  systemTimezone: "Europe/Istanbul",
  agents: [
    { id: "agent-1", name: "Ada" },
    { id: "agent-2", name: "Bob" },
  ],
  models: [
    { provider: "claude", id: "claude-opus", name: "Opus" },
    { provider: "claude", id: "claude-sonnet", name: "Sonnet" },
    { provider: "codex", id: "gpt-5", name: "GPT-5" },
  ],
  providers: [
    { id: "claude", accounts: [{ id: "default" }, { id: "a00000000000000aa" }] },
    { id: "codex", accounts: [{ id: "default" }] },
  ],
  teamServerId: null,
  members: [],
  apiOnline: false,
  currentSignalHome: null,
  signalHomes: [],
  signalFetchStatus: 200,
  servers: [LOCAL_SUMMARY, REMOTE_SUMMARY],
  capabilities: {},
  answers: {},
  refreshIdentity: { ...REMOTE_SUMMARY, name: "Studio 2" },
  applyAppearance: { ...REMOTE_SUMMARY, appearance: { shape: "circle", color: "#112233" } },
  hostStatus: {
    serverName: "Workshop",
    logoUrl: null,
    appearance: null,
    apiUrl: "https://workshop.example.test",
    remoteDesktopReady: false,
    phase: "running",
    configured: true,
  },
  rotateKeyError: null,
  voice: {
    statuses: [
      { modelId: "parakeet-tdt-0.6b-v3", phase: "ready", progress: null, message: null },
      { modelId: "whisper-turbo", phase: "missing", progress: null, message: null },
      { modelId: "elevenlabs-scribe-v2-realtime", phase: "ready", progress: null, message: null },
    ],
    settings: { modelId: "parakeet-tdt-0.6b-v3", language: "automatic" },
  },
  secrets: {},
  secretsFailure: null,
  addedInstance: "a00000000000000bb",
};

const TEAM: Partial<State> = { teamServerId: "server-team", members: [OWNER, ADMIN, MEMBER, GONE] };

function state(change: Partial<State> = {}): State {
  return { ...structuredClone(BASE), ...structuredClone(change) };
}

const at =
  (serverId: string) =>
  (name: string, payload?: unknown): Step => ({
    channel: `host-admin:${name}`,
    params: payload === undefined ? { serverId } : { serverId, payload },
  });
const local = at("local");
const remote = at(REMOTE);

const GETS = [
  "get-timezone",
  "get-turn-limits",
  "get-personality",
  "get-agent-memory-limit",
  "get-memory-review",
  "get-skill-learning",
  "get-browsing-memory",
  "get-machine-alerts",
  "get-prompt-cache-ttl",
  "get-claude-user-setup",
  "get-claude-chrome",
  "get-advanced-features",
  "get-browser-switch",
  "get-browser-tab-limit",
  "get-cache-expiry-compaction",
  "get-claude-compact-window",
  "get-project-scaffold",
  "get-voice-model",
  "get-signal-home",
  "get-audit-log",
  "get-agent-access",
];

const PAYLOAD_GETS: [string, unknown][] = [
  ["get-provider-environment", "claude"],
  ["get-provider-instance", { provider: "claude", accountId: "default" }],
  ["get-model-visibility", "claude"],
];

const UPDATE_CHANNELS: [string, unknown][] = [
  ["restart-host", undefined],
  ["rotate-host-key", undefined],
  ["get-release-status", undefined],
  ["check-release", undefined],
  ["get-update-status", undefined],
  ["check-for-update", undefined],
  ["start-update", "when-idle"],
  ["cancel-update", undefined],
  ["set-update-settings", { autoDownload: true }],
];

const SETS: [string, unknown][] = [
  ["set-timezone", "America/New_York"],
  ["set-turn-limits", { turnLimit: 24, agentTaskLimit: 8 }],
  ["set-personality", { responseStyle: "classic" }],
  ["set-agent-memory-limit", 512],
  ["set-memory-review", 40],
  ["set-skill-learning", "automatic"],
  ["set-browsing-memory", false],
  ["set-machine-alerts", { diskPercent: 80, memoryPercent: 90, cpuPercent: 95, responsibleMemberId: null }],
  ["set-prompt-cache-ttl", "1h"],
  ["set-claude-user-setup", true],
  ["set-claude-chrome", true],
  ["set-advanced-feature", { feature: "routines", enabled: true }],
  ["set-browser-switch", false],
  ["set-browser-tab-limit", 7],
  ["set-cache-expiry-compaction", true],
  ["set-claude-compact-window", 400000],
  ["set-project-scaffold", { templateCopy: false, templateFolder: "", fileMap: true }],
];

const INVALID_SETS: [string, unknown][] = [
  ["set-timezone", "Mars/Olympus"],
  ["set-timezone", 4],
  ["set-turn-limits", { turnLimit: 0, agentTaskLimit: null }],
  ["set-turn-limits", { turnLimit: "unlimited" }],
  ["set-personality", { responseStyle: "loud" }],
  ["set-agent-memory-limit", 100],
  ["set-agent-memory-limit", 0],
  ["set-agent-memory-limit", "512"],
  ["set-memory-review", 15],
  ["set-memory-review", -1],
  ["set-skill-learning", "sometimes"],
  ["set-skill-learning", ""],
  ["set-browsing-memory", "yes"],
  ["set-machine-alerts", { diskPercent: 10, memoryPercent: 90, cpuPercent: 95, responsibleMemberId: null }],
  ["set-machine-alerts", { diskPercent: 80, memoryPercent: 90, cpuPercent: 95, responsibleMemberId: "nobody" }],
  ["set-prompt-cache-ttl", "2h"],
  ["set-claude-user-setup", 1],
  ["set-advanced-feature", { feature: "teleport", enabled: true }],
  ["set-advanced-feature", { feature: "routines" }],
  ["set-browser-tab-limit", 21],
  ["set-claude-compact-window", 99999],
  ["set-project-scaffold", { templateCopy: "yes", templateFolder: "", fileMap: true }],
  ["set-project-scaffold", { templateCopy: true, templateFolder: "/", fileMap: true }],
  ["start-update", "later"],
  ["set-update-settings", {}],
  ["update-identity", { serverName: "x" }],
  ["update-identity", {}],
  ["update-identity", null],
  ["change-voice-model", { action: "explode", modelId: "whisper-turbo" }],
  ["change-voice-model", { action: "download", modelId: "elevenlabs-scribe-v2-realtime" }],
  ["set-signal-home", "Not A Home"],
  ["get-provider-environment", "grok"],
  ["get-provider-instance", { provider: "claude" }],
  ["set-model-visibility", { provider: "Claude!", shown: [] }],
  ["set-model-name", { provider: "claude", id: "claude-opus", name: 5 }],
  ["set-agent-access", { revision: 0, everyone: {}, roles: [], extra: true }],
  ["set-agent-access", { revision: -1, everyone: {}, roles: [] }],
];

const ALL_CAPABILITIES = [
  "advanced-features-v1",
  "agent-access-v1",
  "agent-memory-limit-v1",
  "browser-switch-v1",
  "browser-tab-limit-v1",
  "browsing-memory-v1",
  "cache-expiry-compaction-v1",
  "claude-chrome-v1",
  "claude-compact-window-v1",
  "project-scaffold-v1",
  "claude-user-setup-v1",
  "host-admin-v1",
  "host-appearance-v1",
  "host-key-rotation-v1",
  "host-personality-v1",
  "host-release-v1",
  "host-restart-v1",
  "host-signal-home-v1",
  "host-timezone-v1",
  "host-turn-limits-v1",
  "host-update-v1",
  "host-voice-model-v1",
  "machine-resources-v1",
  "memory-review-v1",
  "model-names-v1",
  "model-visibility-v1",
  "prompt-cache-ttl-v1",
  "provider-environment-v1",
  "provider-instances-v1",
  "server-audit-v1",
  "skill-learning-v1",
];

const UPDATE_STATUS = {
  phase: "available",
  currentVersion: "1.0.0",
  availableVersion: "1.1.0",
  progress: null,
  errorCode: null,
  remoteUpdates: "allowed",
  autoDownload: true,
  autoInstall: false,
  restart: { requestedBy: null, mode: "when-idle", waitingFor: ["agent-1"] },
  extra: "dropped",
};
const RELEASE_STATUS = { currentVersion: "1.0.0", latestVersion: "1.2.0", phase: "available", method: "self-update" };
const MODEL_VISIBILITY = {
  provider: "claude",
  models: [
    { id: "claude-opus", name: "Opus" },
    { id: "claude-sonnet", name: "Sonnet" },
  ],
  shown: ["claude-opus"],
  changed: true,
};
const ACCESS = {
  revision: 3,
  mine: { "agent-1": "manage" },
  everyone: { "agent-1": "view" },
  roles: [{ id: "role-1", name: " Crew ", agents: { "agent-1": "chat" }, memberIds: ["member-1", "member-1"] }],
};

const route = (path: string) => `${REMOTE} ${path}`;
const ANSWERS: Record<string, unknown> = {
  [route("/v1/admin/host/identity")]: {},
  [route("/v1/admin/host/appearance")]: {},
  [route("/v1/admin/host/key/rotate")]: {},
  [route("/v1/admin/host/restart")]: {},
  [route("/v1/host/release/status")]: RELEASE_STATUS,
  [route("/v1/host/release/check")]: { ...RELEASE_STATUS, phase: "checking" },
  [route("/v1/admin/host/update/status")]: UPDATE_STATUS,
  [route("/v1/admin/host/update/check")]: { ...UPDATE_STATUS, phase: "checking", restart: null },
  [route("/v1/admin/host/update/start")]: { ...UPDATE_STATUS, phase: "downloading", progress: 0.25 },
  [route("/v1/admin/host/update/cancel")]: { ...UPDATE_STATUS, phase: "idle" },
  [route("/v1/admin/host/update/settings")]: { ...UPDATE_STATUS, autoInstall: true },
  [route("/v1/host/update/status")]: { ...UPDATE_STATUS, phase: "ready" },
  [route("/v1/host/update/check")]: { ...UPDATE_STATUS, phase: "available" },
  [route("/v1/host/update/start")]: { ...UPDATE_STATUS, phase: "downloading", progress: 0.5 },
  [route("/v1/admin/host/timezone")]: { timezone: null, systemTimezone: "Asia/Tokyo" },
  [route("/v1/admin/host/timezone/update")]: { timezone: "America/New_York", systemTimezone: "Asia/Tokyo" },
  [route("/v1/admin/host/voice-model")]: {
    modelId: "whisper-turbo",
    models: [{ modelId: "whisper-turbo", phase: "ready", progress: null, message: null }],
  },
  [route("/v1/admin/host/voice-model/change")]: {
    modelId: "whisper-turbo",
    models: [{ modelId: "whisper-turbo", phase: "downloading", progress: 0.5, message: null }],
  },
  [route("/v1/admin/host/signal-home")]: { preferred: null, current: "eu-1", homes: [{ id: "eu-1", latencyMs: 42 }] },
  [route("/v1/admin/host/signal-home/update")]: {
    preferred: "eu-1",
    current: "eu-1",
    homes: [{ id: "eu-1", latencyMs: null }],
  },
  [route("/v1/admin/host/turn-limits")]: {
    turnLimit: null,
    automaticTurnLimit: 200,
    agentTaskLimit: null,
    defaultAgentTaskLimit: 4,
  },
  [route("/v1/admin/host/turn-limits/update")]: {
    turnLimit: 24,
    automaticTurnLimit: null,
    agentTaskLimit: 8,
    defaultAgentTaskLimit: 4,
  },
  [route("/v1/host/personality")]: { responseStyle: "natural" },
  [route("/v1/admin/host/personality/update")]: { responseStyle: "classic" },
  [route("/v1/admin/host/agent-memory-limit")]: { limit: 128, choices: [64, 128, 256, 512] },
  [route("/v1/admin/host/agent-memory-limit/update")]: { limit: 512, choices: [64, 128, 256, 512] },
  [route("/v1/admin/host/memory-review")]: { interval: 20, choices: [0, 10, 20, 40] },
  [route("/v1/admin/host/memory-review/update")]: { interval: 40, choices: [0, 10, 20, 40] },
  [route("/v1/admin/host/skill-learning")]: { mode: "ask", choices: ["automatic", "ask", "off"] },
  [route("/v1/admin/host/skill-learning/update")]: { mode: "automatic", choices: ["automatic", "ask", "off"] },
  [route("/v1/admin/host/browsing-memory")]: { enabled: true },
  [route("/v1/admin/host/browsing-memory/update")]: { enabled: false },
  [route("/v1/admin/host/machine/alerts")]: {
    diskPercent: 85,
    memoryPercent: 85,
    cpuPercent: 85,
    responsibleMemberId: null,
  },
  [route("/v1/admin/host/machine/alerts/update")]: {
    diskPercent: 80,
    memoryPercent: 90,
    cpuPercent: 95,
    responsibleMemberId: null,
  },
  [route("/v1/admin/host/prompt-cache-ttl")]: { ttl: "5m" },
  [route("/v1/admin/host/prompt-cache-ttl/update")]: { ttl: "1h" },
  [route("/v1/admin/host/claude-user-setup")]: { enabled: false },
  [route("/v1/admin/host/claude-user-setup/update")]: { enabled: true },
  [route("/v1/admin/host/claude-chrome")]: { enabled: false },
  [route("/v1/admin/host/claude-chrome/update")]: { enabled: true },
  [route("/v1/host/advanced-features")]: {
    routines: false,
    channels: false,
    marketplace: false,
    chatApps: false,
    computerUse: false,
    remoteDesktop: true,
  },
  [route("/v1/admin/host/advanced-features/update")]: {
    routines: true,
    channels: false,
    marketplace: false,
    chatApps: false,
    computerUse: false,
    remoteDesktop: true,
  },
  [route("/v1/host/browser-switch")]: { enabled: true },
  [route("/v1/admin/host/browser-switch/update")]: { enabled: false },
  [route("/v1/host/browser-tab-limit")]: { limit: 3 },
  [route("/v1/admin/host/browser-tab-limit/update")]: { limit: 7 },
  [route("/v1/admin/host/cache-expiry-compaction")]: { enabled: false },
  [route("/v1/admin/host/cache-expiry-compaction/update")]: { enabled: true },
  [route("/v1/admin/host/project-scaffold")]: { templateCopy: true, templateFolder: "", fileMap: true },
  [route("/v1/admin/host/project-scaffold/update")]: { templateCopy: false, templateFolder: "", fileMap: true },
  [route("/v1/admin/host/claude-compact-window")]: { tokens: null },
  [route("/v1/admin/host/claude-compact-window/update")]: { tokens: 400000 },
  [route("/v1/admin/host/provider-environment")]: {
    provider: "claude",
    variables: [{ name: "API_BASE", value: "https://proxy.test", sensitive: false, stored: false }],
  },
  [route("/v1/admin/host/provider-environment/update")]: {
    provider: "claude",
    variables: [{ name: "TOKEN", value: "", sensitive: true, stored: true }],
  },
  [route("/v1/admin/host/provider-instance")]: {
    provider: "claude",
    accountId: "default",
    variables: [],
    cliPath: null,
    launchArguments: ["--verbose"],
  },
  [route("/v1/admin/host/provider-instance/update")]: {
    provider: "claude",
    accountId: "default",
    variables: [],
    cliPath: null,
    launchArguments: [],
  },
  [route("/v1/admin/host/model-visibility")]: MODEL_VISIBILITY,
  [route("/v1/admin/host/model-visibility/update")]: { ...MODEL_VISIBILITY, shown: ["claude-opus", "claude-sonnet"] },
  [route("/v1/admin/host/model-names")]: MODEL_VISIBILITY,
  [route("/v1/admin/host/model-names/update")]: {
    ...MODEL_VISIBILITY,
    models: [
      { id: "claude-opus", name: "Big One" },
      { id: "claude-sonnet", name: "Sonnet" },
    ],
  },
  [route("/v1/agent-access")]: ACCESS,
  [route("/v1/agent-access/set")]: { ...ACCESS, revision: 4 },
  [route("/v1/admin/host/audit")]: {
    entries: [
      {
        id: "entry-1",
        at: "2026-05-01T10:00:00.000Z",
        actor: { id: "member-owner", name: "Olive" },
        change: { kind: "member-joined", member: { id: "member-1", name: "Mia" }, role: "member" },
      },
      { id: "entry-2", at: "2026-05-01T09:00:00.000Z", actor: null, change: { kind: "future-kind" } },
    ],
  },
};

const REMOTE_SETS: [string, unknown][] = [
  ...SETS,
  ["change-voice-model", { action: "download", modelId: "whisper-turbo" }],
  ["set-signal-home", "eu-1"],
  [
    "set-provider-environment",
    { provider: "claude", variables: [{ name: "TOKEN", value: "secret", sensitive: true }] },
  ],
  [
    "set-provider-instance",
    { provider: "claude", accountId: "default", variables: [], cliPath: null, launchArguments: [] },
  ],
  ["set-model-visibility", { provider: "claude", shown: ["claude-opus", "claude-sonnet"] }],
  ["set-model-name", { provider: "claude", id: "claude-opus", name: "Big One" }],
  ["set-agent-access", { revision: 3, everyone: {}, roles: [] }],
  ["update-identity", { serverName: "Studio 2" }],
  ["update-identity", { appearance: { shape: "circle", color: "#112233" } }],
  ["update-identity", { serverName: "Studio 3", appearance: null }],
];

const PNG = { $bytes: Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 0, 0]).toString("base64") };

export const CASES: Case[] = [
  {
    name: "local defaults",
    state: state(),
    steps: [
      ...GETS.map((name) => local(name)),
      ...PAYLOAD_GETS.map(([name, payload]) => local(name, payload)),
      ...UPDATE_CHANNELS.map(([name, payload]) => local(name, payload)),
    ],
  },
  {
    name: "local changes",
    state: state(TEAM),
    steps: [
      ...SETS.map(([name, payload]) => local(name, payload)),
      ...GETS.map((name) => local(name)),
      local("set-browsing-memory", true),
      local("set-browser-switch", true),
      local("set-skill-learning", "automatic"),
      local("set-skill-learning", "off"),
      local("set-timezone", null),
      local("set-turn-limits", { turnLimit: "unlimited", agentTaskLimit: null }),
      local("set-claude-compact-window", null),
      local("set-personality", { responseStyle: "natural" }),
      local("set-machine-alerts", {
        diskPercent: 70,
        memoryPercent: 75,
        cpuPercent: 99,
        responsibleMemberId: "member-admin",
      }),
      local("set-machine-alerts", {
        diskPercent: 70,
        memoryPercent: 75,
        cpuPercent: 99,
        responsibleMemberId: "member-1",
      }),
      local("set-machine-alerts", {
        diskPercent: 70,
        memoryPercent: 75,
        cpuPercent: 99,
        responsibleMemberId: "member-gone",
      }),
    ],
  },
  {
    name: "invalid payloads",
    state: state(TEAM),
    steps: [
      ...INVALID_SETS.map(([name, payload]) => local(name, payload)),
      { channel: "host-admin:get-timezone", params: null },
      { channel: "host-admin:get-timezone", params: { serverId: "" } },
      { channel: "host-admin:get-timezone", params: { serverId: 5 } },
    ],
  },
  {
    name: "old and damaged files",
    files: {
      "codebot-server-timezone-v1.json": '{"version":1,"timezone":"Not/AZone"}',
      "codebot-host-turn-limits-v1.json": '{"version":1,"turnLimit":500,"agentTaskLimit":3}',
      "codebot-server-personality-v1.json": "{not json",
      "codebot-agent-memory-limit-v1.json": '{"version":2,"limit":64}',
      "codebot-memory-review-v1.json": '{"version":1,"interval":10,"extra":true}',
      "codebot-skill-learning-v1.json": '{"version":1,"mode":"automatic"}',
      "codebot-browsing-memory-v1.json": '{"version":1,"enabled":"no"}',
      "codebot-machine-alerts-v1.json":
        '{"version":1,"diskPercent":60,"memoryPercent":61,"cpuPercent":62,"responsibleMemberId":null}',
      "codebot-prompt-cache-ttl-v1.json": "",
      "codebot-advanced-features-v1.json": '{"version":1,"features":{"routines":true,"bogus":true}}',
      "codebot-browser-tab-limit-v1.json": '{"version":1,"limit":2.5}',
      "codebot-claude-compact-window-v1.json": '{"version":1,"tokens":1000000}',
      "codebot-project-scaffold-v1.json": '{"version":1,"templateCopy":"yes","templateFolder":"","fileMap":true}',
      "codebot-provider-environment-v1.json":
        '{"version":1,"providers":{"claude":[{"name":"API_BASE","value":"https://x.test","sensitive":false},{"name":"TOKEN","sensitive":true},{"bad":1}],"grok":[]}}',
      "codebot-provider-instances-v1.json":
        '{"version":1,"instances":{"claude:a00000000000000aa":{"variables":[{"name":"MODE","sensitive":false,"value":"fast"}],"cliPath":null,"launchArguments":["--debug"]}}}',
      "codebot-model-visibility-v1.json":
        '{"version":1,"providers":{"claude":{"hidden":["claude-sonnet",4]},"codex":{"hidden":"x"}}}',
      "codebot-model-names-v1.json": '{"version":1,"names":{"claude":{"claude-opus":"Big"}}}',
      "codebot-agent-access-v1.json":
        '{"version":1,"servers":{"server-team":{"revision":2,"everyone":{"agent-1":"chat"},"roles":[{"id":"role-1","name":" Crew ","agents":{"agent-2":"manage"},"memberIds":["member-1"]}],"owners":{"agent-2":"member-1","agent-3":7}}}}',
      "codebot-server-audit-v1.json":
        '{"version":1,"servers":{"server-team":[{"id":"e1","at":"2026-04-01T00:00:00.000Z","actor":null,"change":{"kind":"role-created","role":{"id":"role-1","name":"Crew"}}},{"id":"e2","at":"bad","actor":null,"change":{"kind":"role-created","role":{"id":"r","name":"R"}}},{"id":"e3","at":"2026-04-02T00:00:00.000Z","actor":null,"change":{"kind":"unknown-kind"}}]}}',
      "codebot-signal-home-v1.json": '{"version":1,"home":"Bad Id"}',
    },
    state: state({ ...TEAM, secrets: { "codebot:provider-env:claude:TOKEN": "kept" } }),
    steps: [
      ...GETS.map((name) => local(name)),
      ...PAYLOAD_GETS.map(([name, payload]) => local(name, payload)),
      local("get-provider-instance", { provider: "claude", accountId: "a00000000000000aa" }),
      local("get-model-visibility", "codex"),
    ],
  },
  {
    name: "closed agent access",
    files: { "codebot-agent-access-v1.json": '{"version":1,"servers":{"server-team":{"revision":"1"}}}' },
    state: state(TEAM),
    steps: [
      local("get-agent-access"),
      local("set-agent-access", { revision: 0, everyone: { "agent-1": "view" }, roles: [] }),
      local("get-agent-access"),
      local("get-audit-log"),
    ],
  },
  {
    name: "agent access and audit",
    state: state(TEAM),
    steps: [
      local("get-agent-access"),
      local("set-agent-access", {
        revision: 0,
        everyone: { "agent-1": "view", "agent-9": "chat" },
        roles: [{ id: "role-1", name: " Crew ", agents: { "agent-2": "manage" }, memberIds: ["member-1", "member-1"] }],
      }),
      local("set-agent-access", { revision: 0, everyone: {}, roles: [] }),
      local("set-agent-access", {
        revision: 1,
        everyone: { "agent-1": "chat" },
        roles: [
          { id: "role-1", name: "Crew B", agents: {}, memberIds: ["member-admin"] },
          { id: "role-2", name: "New", agents: {}, memberIds: [] },
        ],
      }),
      local("set-agent-access", { revision: 2, everyone: { "agent-1": "chat" }, roles: [] }),
      local("get-agent-access"),
      local("get-audit-log"),
    ],
  },
  {
    name: "agent access without a team",
    state: state(),
    steps: [
      local("get-agent-access"),
      local("set-agent-access", { revision: 0, everyone: {}, roles: [] }),
      local("get-audit-log"),
    ],
  },
  {
    name: "provider environment",
    state: state({ secrets: { "codebot:provider-env:claude:OLD": "old" } }),
    steps: [
      local("set-provider-environment", {
        provider: "claude",
        variables: [
          { name: "API_BASE", value: "https://proxy.test", sensitive: false },
          { name: "TOKEN", value: "secret-1", sensitive: true },
        ],
      }),
      local("get-provider-environment", "claude"),
      local("set-provider-environment", {
        provider: "claude",
        variables: [
          { name: "API_BASE", value: "https://proxy.test", sensitive: false },
          { name: "TOKEN", value: null, sensitive: true },
        ],
      }),
      local("set-provider-environment", {
        provider: "claude",
        variables: [{ name: "TOKEN", value: null, sensitive: true }],
      }),
      local("set-provider-environment", {
        provider: "claude",
        variables: [{ name: "NEW", value: null, sensitive: true }],
      }),
      local("set-provider-environment", {
        provider: "claude",
        variables: [{ name: "PATH", value: "/x", sensitive: false }],
      }),
      local("set-provider-environment", {
        provider: "claude",
        variables: [{ name: "1BAD", value: "x", sensitive: false }],
      }),
      local("set-provider-environment", {
        provider: "claude",
        variables: [
          { name: "A", value: "1", sensitive: false },
          { name: "A", value: "2", sensitive: false },
        ],
      }),
      local("set-provider-environment", {
        provider: "codex",
        variables: [{ name: "LONG", value: "x".repeat(8193), sensitive: false }],
      }),
      local("set-provider-environment", { provider: "codex", variables: [] }),
      local("set-provider-environment", {
        provider: "antigravity",
        variables: [{ name: "PLAIN", value: "yes", sensitive: false }],
      }),
      local("get-provider-environment", "antigravity"),
      local("set-provider-environment", { provider: "claude", variables: [] }),
      local("get-provider-environment", "claude"),
    ],
  },
  {
    name: "provider environment secrets too large",
    state: state({ secretsFailure: "too-large" }),
    steps: [
      local("set-provider-environment", {
        provider: "claude",
        variables: [{ name: "TOKEN", value: "big", sensitive: true }],
      }),
      local("get-provider-environment", "claude"),
    ],
  },
  {
    name: "provider instances",
    state: state(),
    steps: [
      local("get-provider-instance", { provider: "claude", accountId: "missing" }),
      local("get-provider-instance", { provider: "grok", accountId: "default" }),
      local("set-provider-instance", {
        provider: "claude",
        accountId: "a00000000000000aa",
        variables: [
          { name: "MODE", value: "fast", sensitive: false },
          { name: "KEY", value: "k-1", sensitive: true },
        ],
        cliPath: null,
        launchArguments: ["--verbose"],
      }),
      local("get-provider-instance", { provider: "claude", accountId: "a00000000000000aa" }),
      local("set-provider-instance", {
        provider: "claude",
        accountId: "a00000000000000aa",
        variables: [{ name: "KEY", value: null, sensitive: true }],
        cliPath: "relative/path",
        launchArguments: [],
      }),
      local("set-provider-instance", {
        provider: "claude",
        accountId: "a00000000000000aa",
        variables: [{ name: "KEY", value: null, sensitive: true }],
        cliPath: null,
        launchArguments: ["--dangerously-skip-permissions", "-p"],
      }),
      local("set-provider-instance", {
        provider: "claude",
        accountId: "a00000000000000aa",
        variables: [],
        cliPath: null,
        launchArguments: [],
      }),
      local("get-provider-instance", { provider: "claude", accountId: "a00000000000000aa" }),
      local("set-provider-instance", {
        provider: "codex",
        accountId: null,
        label: "Second",
        variables: [{ name: "PLAIN", value: "1", sensitive: false }],
        cliPath: null,
        launchArguments: [],
      }),
      local("get-provider-instance", { provider: "codex", accountId: "a00000000000000bb" }),
      local("set-provider-instance", {
        provider: "missing",
        accountId: null,
        variables: [],
        cliPath: null,
        launchArguments: [],
      }),
      local("set-provider-instance", { provider: "claude", variables: [], cliPath: null, launchArguments: [] }),
      local("set-provider-instance", {
        provider: "claude",
        accountId: "a00000000000000cc",
        variables: [],
        cliPath: null,
        launchArguments: [],
      }),
    ],
  },
  {
    name: "provider instance add fails",
    state: state({ addedInstance: { __error: { message: "The provider is busy.", reference: "code/provider_busy" } } }),
    steps: [
      local("set-provider-instance", {
        provider: "claude",
        accountId: null,
        label: null,
        variables: [],
        cliPath: null,
        launchArguments: [],
      }),
    ],
  },
  {
    name: "model visibility and names",
    state: state(),
    steps: [
      local("get-model-visibility", "claude"),
      local("set-model-visibility", { provider: "claude", shown: ["claude-opus"] }),
      local("set-model-visibility", { provider: "claude", shown: ["claude-opus", "claude-opus", "gone"] }),
      local("set-model-name", { provider: "claude", id: "claude-opus", name: "  Big One  " }),
      local("get-model-visibility", "claude"),
      local("set-model-name", { provider: "claude", id: "claude-opus", name: null }),
      local("set-model-name", { provider: "claude", id: "claude-opus", name: "" }),
      local("set-model-visibility", { provider: "claude", shown: null }),
      local("get-model-visibility", "claude"),
      local("get-model-visibility", "unknown-provider"),
    ],
  },
  {
    name: "voice model",
    state: state(),
    steps: [
      local("get-voice-model"),
      local("change-voice-model", { action: "select", modelId: "whisper-turbo" }),
      local("change-voice-model", { action: "download", modelId: "whisper-turbo" }),
      local("change-voice-model", { action: "cancel", modelId: "whisper-turbo" }),
      local("change-voice-model", { action: "remove", modelId: "bark-3.0-plus" }),
    ],
  },
  {
    name: "signal home",
    state: state({
      ...TEAM,
      apiOnline: true,
      currentSignalHome: "eu-1",
      signalHomes: [{ id: "eu-1", url: "wss://signal-eu.example.test/socket" }],
    }),
    steps: [
      local("get-signal-home"),
      local("get-signal-home"),
      local("set-signal-home", "us-9"),
      local("set-signal-home", "eu-1"),
      local("set-signal-home", null),
    ],
  },
  {
    name: "signal home without answers",
    state: state({
      ...TEAM,
      apiOnline: true,
      signalFetchStatus: 503,
      signalHomes: [{ id: "eu-2", url: "ws://signal.example.test:8080/x" }],
    }),
    steps: [local("get-signal-home"), local("set-signal-home", "eu-2")],
  },
  {
    name: "signal home offline and failing",
    state: state({
      ...TEAM,
      apiOnline: true,
      signalHomes: { __error: { message: "Sign in again.", reference: "http/401/unauthorized" } },
    }),
    steps: [local("get-signal-home"), local("set-signal-home", "eu-1"), local("set-signal-home", null)],
  },
  {
    name: "identity",
    state: state(),
    steps: [
      local("update-identity", { serverName: "  Workshop  " }),
      local("update-identity", { logo: { mimeType: "image/png", bytes: PNG } }),
      local("update-identity", { logo: null, appearance: { shape: "square", color: null } }),
      local("update-identity", { logo: { mimeType: "image/png", bytes: { $bytes: "AAAA" } } }),
      local("update-identity", { appearance: { shape: "blob", color: null } }),
      local("rotate-host-key"),
    ],
  },
  {
    name: "identity failures",
    state: state({
      hostStatus: { __error: { message: "EACCES: permission denied, open '/x/logo.png'" } },
      rotateKeyError: { message: "The host is not set up.", reference: "code/host_not_configured" },
      servers: [REMOTE_SUMMARY],
    }),
    steps: [local("update-identity", { serverName: "Workshop" }), local("rotate-host-key")],
  },
  {
    name: "remote without capabilities",
    state: state(),
    steps: [
      ...GETS.map((name) => remote(name)),
      ...PAYLOAD_GETS.map(([name, payload]) => remote(name, payload)),
      ...UPDATE_CHANNELS.map(([name, payload]) => remote(name, payload)),
      ...REMOTE_SETS.map(([name, payload]) => remote(name, payload)),
    ],
  },
  {
    name: "remote with capabilities",
    state: state({ capabilities: { [REMOTE]: ALL_CAPABILITIES }, answers: ANSWERS }),
    steps: [
      ...GETS.map((name) => remote(name)),
      ...PAYLOAD_GETS.map(([name, payload]) => remote(name, payload)),
      ...UPDATE_CHANNELS.map(([name, payload]) => remote(name, payload)),
      ...REMOTE_SETS.map(([name, payload]) => remote(name, payload)),
    ],
  },
  {
    name: "remote member updates and older hosts",
    state: state({
      servers: [LOCAL_SUMMARY, { ...REMOTE_SUMMARY, role: "member" }],
      capabilities: {
        [REMOTE]: ["host-member-update-v1", "host-update-v1", "model-visibility-v1", "host-key-rotation-v1"],
      },
      answers: ANSWERS,
      refreshIdentity: { __error: { message: "Offline.", reference: "network/fetch" } },
    }),
    steps: [
      remote("get-update-status"),
      remote("check-for-update"),
      remote("start-update", "now"),
      remote("cancel-update"),
      remote("set-update-settings", { autoInstall: true }),
      remote("get-model-visibility", "claude"),
      remote("set-model-visibility", { provider: "claude", shown: null }),
      remote("set-model-name", { provider: "claude", id: "claude-opus", name: "X" }),
      remote("rotate-host-key"),
      remote("get-personality"),
    ],
  },
  {
    name: "remote failures and bad answers",
    state: state({
      capabilities: { [REMOTE]: ALL_CAPABILITIES },
      answers: {
        [route("/v1/admin/host/timezone")]: { timezone: 5, systemTimezone: "UTC" },
        [route("/v1/host/release/status")]: {
          currentVersion: "1",
          latestVersion: null,
          phase: "nope",
          method: "manual",
        },
        [route("/v1/admin/host/turn-limits")]: { __error: { message: "HTTP 503: unavailable" } },
        [route("/v1/agent-access")]: { revision: 1, mine: { "agent-1": "boss" } },
        [route("/v1/admin/host/audit")]: {
          entries: [{ id: "e", at: "2026-01-01T00:00:00.000Z", actor: null, change: { kind: "role-created" } }],
        },
        [route("/v1/admin/host/identity")]: { __error: { message: "Forbidden.", reference: "http/403/forbidden" } },
      },
      applyAppearance: { __error: { message: "Gone.", reference: "code/gone" } },
    }),
    steps: [
      remote("get-timezone"),
      remote("get-release-status"),
      remote("get-turn-limits"),
      remote("get-agent-access"),
      remote("get-audit-log"),
      remote("get-memory-review"),
      remote("update-identity", { serverName: "Studio 4" }),
      remote("update-identity", { appearance: null }),
      { channel: "host-admin:get-timezone", params: { serverId: "srv-unknown" } },
    ],
  },
  {
    name: "read-only data folder",
    readOnly: true,
    state: state(TEAM),
    steps: [
      local("set-timezone", "Asia/Tokyo"),
      local("get-timezone"),
      local("set-agent-memory-limit", 64),
      local("set-agent-access", { revision: 0, everyone: { "agent-1": "view" }, roles: [] }),
      local("get-audit-log"),
      local("set-model-visibility", { provider: "claude", shown: [] }),
      local("set-model-name", { provider: "claude", id: "claude-opus", name: "N" }),
      local("set-provider-environment", {
        provider: "claude",
        variables: [{ name: "A", value: "1", sensitive: false }],
      }),
      local("set-provider-instance", {
        provider: "claude",
        accountId: "a00000000000000aa",
        variables: [],
        cliPath: null,
        launchArguments: ["-v"],
      }),
      local("set-signal-home", null),
    ],
  },
];

type AuditMember = {
  id: string;
  username: string;
  name: string | null;
  role: string;
  disabled?: boolean;
  createdAt: unknown;
};

/** `memberAuditChanges(before, after)` of server-audit-store.ts (the Team API of the host records them). */
export const MEMBER_AUDIT_CASES: { before: AuditMember[]; after: AuditMember[] }[] = [
  { before: [], after: [OWNER, ADMIN, MEMBER] },
  { before: [OWNER, ADMIN], after: [OWNER, { ...ADMIN, role: "member" }, MEMBER] },
  { before: [OWNER, ADMIN, MEMBER], after: [OWNER, { ...MEMBER, disabled: true }] },
  { before: [OWNER, { ...MEMBER, disabled: true }], after: [OWNER, MEMBER] },
  {
    before: [OWNER],
    after: [
      { ...OWNER, role: "admin" },
      { ...MEMBER, createdAt: "not a date" },
    ],
  },
  {
    before: [{ ...ADMIN, role: "owner" }],
    after: [ADMIN, { ...MEMBER, createdAt: 1767225600000 }, { ...GONE, disabled: false }],
  },
  {
    before: [MEMBER, MEMBER],
    after: [
      { ...MEMBER, name: "x".repeat(250) },
      { ...ADMIN, createdAt: null },
    ],
  },
];
