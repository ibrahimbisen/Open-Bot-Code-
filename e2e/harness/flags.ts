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
    note: "Codex app-server driven by the Rust provider-host.",
  },
  {
    name: "claude",
    owner: "p3-claude (S2b)",
    flags: { CODEBOT_RUST_CLAUDE: "1" },
    sidecars: [],
    note: "Rust Claude client; only Claude agents use it (the scenarios use a fake Codex).",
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
    flags: {
      ...CORE,
      CODEBOT_RUST_GROUPS: "explorer,localServers",
      CODEBOT_RUST_WORKSPACE: "1",
      CODEBOT_RUST_WHATSAPP: "1",
      CODEBOT_RUST_DB: "1",
      ...allDbAreas,
      CODEBOT_RUST_PROVIDERS: "1",
      CODEBOT_RUST_ACP_FACADE: "1",
      CODEBOT_RUST_CLAUDE: "1",
      CODEBOT_RUST_RUNTIME: "1,turns,channels,data,tools",
      CODEBOT_RUST_WORKFLOWS: "1",
      CODEBOT_RUST_BROWSER: "1",
      CODEBOT_RUST_BROWSER_PAGES: "1",
      CODEBOT_RUST_MESSAGING: "1",
      CODEBOT_RUST_TEAM: "1",
      CODEBOT_RUST_SERVICES: "1",
      CODEBOT_RUST_CATALOG: "1",
    },
    sidecars: [
      "codebot-core",
      "codebot-db-host",
      "codebot-main-db",
      "provider-host",
      "codebot-browser-host",
      "catalog-probe",
    ],
    logLines: [TURN_ENGINE, TOOL_ROUTER],
    note: "Every switch that has a reader in the app, at once (CODEBOT_RUST_REMOTE stays off by decision).",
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
  const custom = /^custom:(.+)$/u.exec(name);
  if (!custom?.[1]) throw new Error(`Unknown profile ${name}. Known: ${PROFILES.map((p) => p.name).join(", ")}`);
  const flags = Object.fromEntries(
    custom[1].split(",").map((pair) => {
      const [key, value = "1"] = pair.split("=");
      return [key?.trim() ?? "", value.trim()];
    }),
  );
  return { name, owner: "custom", flags, sidecars: [], note: "Custom flag set from the command line." };
}
