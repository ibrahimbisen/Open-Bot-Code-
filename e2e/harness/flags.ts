import { createHash } from "node:crypto";

export interface FlagProfile {
  name: string;
  owner: string;
  flags: Record<string, string>;
  sidecars: string[];
  note: string;
  keepWorkerArgv?: boolean;
  optional?: boolean;
  logLines?: string[];
}

const TURN_ENGINE = "The Rust turn engine runs new turns.";
const TOOL_ROUTER = "The Rust tool router answers CodeBot tools.";

export const DB_AREAS = [
  "memory",
  "roster",
  "usage",
  "threads",
  "routines",
  "mcp",
  "workflows",
  "channels",
  "agentstate",
  "browser",
  "messaging",
  "projects",
  "routineextras",
  "mailbox",
] as const;

const AREA_NAMES: ReadonlySet<string> = new Set(DB_AREAS);

const CORE = { CODEBOT_RUST_CORE: "1" };

const allDbAreas = Object.fromEntries(DB_AREAS.map((area) => [`CODEBOT_RUST_DB_${area.toUpperCase()}`, "1"]));

const RUNTIME_ALL = "1,turns,channels,data,tools";

const ALL_FLAGS: Record<string, string> = {
  ...CORE,
  CODEBOT_RUST_GROUPS: "explorer,localServers",
  CODEBOT_RUST_WORKSPACE: "1",
  CODEBOT_RUST_WHATSAPP: "1",
  CODEBOT_RUST_DB: "1",
  ...allDbAreas,
  CODEBOT_RUST_PROVIDERS: "1",
  CODEBOT_RUST_ACP_FACADE: "1",
  CODEBOT_RUST_CLAUDE: "1",
  CODEBOT_RUST_RUNTIME: RUNTIME_ALL,
  CODEBOT_RUST_WORKFLOWS: "1",
  CODEBOT_RUST_BROWSER: "1",
  CODEBOT_RUST_BROWSER_PAGES: "1",
  CODEBOT_RUST_MESSAGING: "1",
  CODEBOT_RUST_TEAM: "1",
  CODEBOT_RUST_SERVICES: "1",
  CODEBOT_RUST_CATALOG: "1",
};

const DB_FLAGS: ReadonlySet<string> = new Set(["CODEBOT_RUST_DB", ...Object.keys(allDbAreas)]);

export const PROFILES: FlagProfile[] = [
  { name: "off", owner: "-", flags: {}, sidecars: [], note: "Baseline: every CODEBOT_RUST_* switch off." },
  {
    name: "core",
    owner: "CORE2",
    flags: { ...CORE, CODEBOT_RUST_GROUPS: "explorer" },
    sidecars: ["codebot-core"],
    note: "codebot-core sidecar with the explorer group routed to Rust.",
  },
  {
    name: "db",
    owner: "DB (WP2 / p4-db)",
    flags: { CODEBOT_RUST_DB: "1" },
    sidecars: ["codebot-db-host"],
    note: "Shared-data (agent tables) host is the Rust codebot-db-host.",
  },
  {
    name: "db-areas",
    owner: "DB-A / DB-B (p4-db)",
    flags: { ...CORE, ...allDbAreas },
    sidecars: ["codebot-core", "codebot-main-db"],
    note: "All 14 CODEBOT_RUST_DB_<AREA> switches: Rust migrates codebot.db and serves the area statements.",
  },
  {
    name: "db-areas-inspect",
    owner: "DB-A / DB-B (p4-db)",
    flags: { ...CORE, ...allDbAreas },
    sidecars: ["codebot-core", "codebot-main-db"],
    keepWorkerArgv: true,
    note: "As db-areas, but worker threads keep the inherited --inspect-brk: checks the app's own worker fix in db-sync.ts.",
  },
  {
    name: "providers",
    owner: "p3-providers (S2a)",
    flags: { CODEBOT_RUST_PROVIDERS: "1" },
    sidecars: ["provider-host"],
    note: "Codex app-server and the ACP agents (fake Kimi, fake custom agent) run under the Rust provider-host.",
  },
  {
    name: "acp-facade",
    owner: "p3-providers (S2a)",
    flags: { CODEBOT_RUST_PROVIDERS: "1", CODEBOT_RUST_ACP_FACADE: "1" },
    sidecars: ["provider-host"],
    note: "As providers, and custom ACP agents speak through the Rust ACP facade (scenario acp).",
  },
  {
    name: "claude",
    owner: "p3-claude (S2b)",
    flags: { CODEBOT_RUST_CLAUDE: "1" },
    sidecars: ["claude-host"],
    note: "The Rust claude-host runs the Claude CLI (the fake Claude Code CLI in scenarios claude and providers-restart).",
  },
  {
    name: "runtime",
    owner: "RT (p4-runtime)",
    flags: { ...CORE, CODEBOT_RUST_RUNTIME: "1" },
    sidecars: ["codebot-core"],
    note: "Plan chains, context budgets and text builders in Rust.",
  },
  {
    name: "runtime-turns",
    owner: "RT-WIRE",
    flags: { ...CORE, CODEBOT_RUST_RUNTIME: "1,turns" },
    sidecars: ["codebot-core"],
    logLines: [TURN_ENGINE],
    note: "The Rust turn loop owns turns (RustTurnRoute).",
  },
  {
    name: "runtime-data",
    owner: "RT-WIRE",
    flags: { ...CORE, CODEBOT_RUST_RUNTIME: "1,turns,channels,data,tools" },
    sidecars: ["codebot-core"],
    logLines: [TURN_ENGINE, TOOL_ROUTER],
    note: "Rust turn loop, channel turns, conversation/session/usage reads from the sidecar's app database, and the CodeBot tool router.",
  },
  {
    name: "runtime-tools",
    owner: "RT-WIRE",
    flags: { ...CORE, CODEBOT_RUST_RUNTIME: "1,tools" },
    sidecars: ["codebot-core"],
    logLines: [TOOL_ROUTER],
    note: "The CodeBot tool router in Rust (runtime:tools.*): data tools, sidebar tools; turns stay on TypeScript.",
  },
  {
    name: "workflows",
    owner: "WF (p4-workflows)",
    flags: { ...CORE, CODEBOT_RUST_WORKFLOWS: "1" },
    sidecars: ["codebot-core"],
    note: "Workflow run planning and project rules in Rust.",
  },
  {
    name: "browser",
    owner: "p4-core (S3 browser)",
    flags: { CODEBOT_RUST_BROWSER: "1", CODEBOT_RUST_BROWSER_PAGES: "1" },
    sidecars: ["codebot-browser-host"],
    note: "Browser host and hosted pages in Rust (headless Chrome for Testing).",
  },
  {
    name: "messaging",
    owner: "MSG2",
    flags: { ...CORE, CODEBOT_RUST_MESSAGING: "1" },
    sidecars: ["codebot-core"],
    note: "Messaging direct mode (own bot token) through codebot-core.",
  },
  {
    name: "team",
    owner: "p4-team (S8)",
    flags: { ...CORE, CODEBOT_RUST_TEAM: "1" },
    sidecars: ["codebot-core"],
    note: "Team API protocol checks and public routes in the Rust front.",
  },
  {
    name: "services",
    owner: "SVC (p5-services)",
    flags: { ...CORE, CODEBOT_RUST_SERVICES: "1" },
    sidecars: ["codebot-core"],
    note: "Skill install state, local skill library and model server reads in Rust.",
  },
  {
    name: "catalog",
    owner: "CAT (p2-catalog)",
    flags: { CODEBOT_RUST_CATALOG: "1" },
    sidecars: ["catalog-probe"],
    note: "Skill catalog reads through catalog-probe.",
  },
  {
    name: "catalog-inspect",
    owner: "CAT (p2-catalog)",
    flags: { CODEBOT_RUST_CATALOG: "1" },
    sidecars: ["catalog-probe"],
    keepWorkerArgv: true,
    note: "As catalog, but worker threads keep the inherited --inspect-brk: checks the app's own worker fix in catalog-sync.ts.",
  },
  {
    name: "workspace",
    owner: "WS (p2-workspace)",
    flags: { ...CORE, CODEBOT_RUST_WORKSPACE: "1" },
    sidecars: ["codebot-core"],
    note: "Local server processes start under the Rust core (the team scenario creates one).",
  },
  {
    name: "whatsapp",
    owner: "WA (whatsapp)",
    flags: { ...CORE, CODEBOT_RUST_WHATSAPP: "1" },
    sidecars: ["codebot-core"],
    note: "Rust WhatsApp connector selected; no WhatsApp mock, so this checks that the rest of the app is unchanged.",
  },
  {
    name: "remote",
    owner: "p4-remote (S10)",
    flags: { CODEBOT_RUST_REMOTE: "1" },
    sidecars: [],
    optional: true,
    note: "Computer Use and remote desktop launching in Rust (decision: stays off).",
  },
  {
    name: "all",
    owner: "all streams",
    flags: ALL_FLAGS,
    sidecars: [
      "codebot-core",
      "codebot-db-host",
      "codebot-main-db",
      "provider-host",
      "claude-host",
      "codebot-browser-host",
      "catalog-probe",
    ],
    logLines: [TURN_ENGINE, TOOL_ROUTER],
    note: "Every switch that has a reader in the app, at once (CODEBOT_RUST_REMOTE stays off by decision).",
  },
  {
    name: "runtime-db",
    owner: "RT-WIRE3 / DB-A / DB-B",
    flags: { ...CORE, CODEBOT_RUST_DB: "1", ...allDbAreas, CODEBOT_RUST_RUNTIME: RUNTIME_ALL },
    sidecars: ["codebot-core", "codebot-db-host", "codebot-main-db"],
    logLines: [TURN_ENGINE, TOOL_ROUTER],
    optional: true,
    note: "The Rust runtime (every part) with every DB switch: splits a result of all.",
  },
  {
    name: "all-but-db",
    owner: "all streams",
    flags: Object.fromEntries(Object.entries(ALL_FLAGS).filter(([key]) => !DB_FLAGS.has(key))),
    sidecars: ["codebot-core", "provider-host", "claude-host", "codebot-browser-host", "catalog-probe"],
    logLines: [TURN_ENGINE, TOOL_ROUTER],
    optional: true,
    note: "all without CODEBOT_RUST_DB and the 14 DB areas: splits a result of all.",
  },
];

export const DEAD_FLAGS = ["CODEBOT_RUST_MAIN_DB", "CODEBOT_RUST_OS"];

export function profileByName(name: string): FlagProfile {
  const found = PROFILES.find((profile) => profile.name === name);
  if (found) return found;
  const area = /^db-area:([a-z]+)$/u.exec(name);
  if (area?.[1] && AREA_NAMES.has(area[1]))
    return {
      name,
      owner: "DB-A / DB-B (p4-db)",
      flags: { ...CORE, [`CODEBOT_RUST_DB_${area[1].toUpperCase()}`]: "1" },
      sidecars: ["codebot-core", "codebot-main-db"],
      note: `Only CODEBOT_RUST_DB_${area[1].toUpperCase()} (with the core).`,
    };
  const runtimeArea = /^runtime-db-area:([a-z]+)$/u.exec(name);
  if (runtimeArea?.[1] && AREA_NAMES.has(runtimeArea[1]))
    return {
      name,
      owner: "RT-WIRE3 / DB-A / DB-B",
      flags: { ...CORE, CODEBOT_RUST_RUNTIME: RUNTIME_ALL, [`CODEBOT_RUST_DB_${runtimeArea[1].toUpperCase()}`]: "1" },
      sidecars: ["codebot-core", "codebot-main-db"],
      logLines: [TURN_ENGINE, TOOL_ROUTER],
      note: `The Rust runtime (every part) with only CODEBOT_RUST_DB_${runtimeArea[1].toUpperCase()}.`,
    };
  const custom = /^custom:(.+)$/u.exec(name);
  if (!custom?.[1]) throw new Error(`Unknown profile ${name}. Known: ${PROFILES.map((p) => p.name).join(", ")}`);
  return {
    name,
    owner: "custom",
    flags: customFlags(custom[1]),
    sidecars: [],
    note: "Custom flag set from the command line.",
  };
}

function customFlags(text: string): Record<string, string> {
  const flags: Record<string, string> = {};
  let last: string | null = null;
  for (const piece of text
    .split(",")
    .map((part) => part.trim())
    .filter(Boolean)) {
    const equals = piece.indexOf("=");
    if (equals > 0) {
      last = piece.slice(0, equals).trim();
      flags[last] = piece.slice(equals + 1).trim();
    } else if (/^CODEBOT_[A-Z0-9_]+$/u.test(piece)) {
      last = piece;
      flags[piece] = "1";
    } else if (last) {
      flags[last] = `${flags[last] ?? ""},${piece}`;
    } else {
      throw new Error(`Custom flag set: "${piece}" is neither KEY=VALUE nor a CODEBOT_* name.`);
    }
  }
  return flags;
}

export function splitProfileList(text: string): string[] {
  const names: string[] = [];
  for (const part of text
    .split(",")
    .map((piece) => piece.trim())
    .filter(Boolean)) {
    const last = names.at(-1);
    const known = PROFILES.some((profile) => profile.name === part) || /^(custom|db-area|runtime-db-area):/u.test(part);
    if (last?.startsWith("custom:") && !known) names[names.length - 1] = `${last},${part}`;
    else names.push(part);
  }
  return names;
}

export function folderName(name: string): string {
  const plain = name.replace(/[^a-z0-9-]+/giu, "_");
  if (plain.length <= 48) return plain;
  return `${plain.slice(0, 39)}-${createHash("sha256").update(name).digest("hex").slice(0, 8)}`;
}
