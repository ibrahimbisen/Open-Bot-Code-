// biome-ignore-all lint: recorder script, run by hand with bun.
// Records `context.agentEnvironment(inherited, gitConfig)` of `application-services.ts` with the real TS parts:
//   bun --preload ./crates/connectors/tests/ts/electron-stub.ts crates/connectors/tests/ts/record-agent-environment.ts
// Writes crates/connectors/tests/fixtures/agent-environment.cases.json; `tests/agent_environment_parity.rs` replays it.
// The GitHub part is the real `GitHubConnectorService.agentEnvironment` over a fake store (connected: a record; not
// connected: none), so only the variable building is recorded; nothing is loaded, written or fetched.
import { writeFileSync } from "node:fs";
import { resolve } from "node:path";
import { agentDisplayEnvironment } from "../../../../src/main/agent-display";
import { GitHubConnectorService } from "../../../../src/main/github-connector-service";

interface Case {
  name: string;
  platform: NodeJS.Platform;
  environment: Record<string, string>;
  inherited: Record<string, string>;
  gitConfig: "parameters" | "count";
  connected: boolean;
  app: boolean;
  toolDirectory: string;
}

const record = {
  accessToken: "ghu_recorded_access_token_0001",
  accessTokenExpiresAt: 4_102_444_800_000,
  refreshToken: "ghr_recorded_refresh_token_0001",
  refreshTokenExpiresAt: 4_102_444_800_000,
  login: "octo",
  avatarUrl: null,
};

function service(item: Case) {
  const store = { read: () => (item.connected ? record : null) };
  return new GitHubConnectorService({
    app: item.app ? { clientId: "Iv1.test", slug: "codebot-test" } : null,
    store: store as never,
    toolDirectory: item.toolDirectory,
    apiUrl: "http://api.test",
    openExternal: async () => {},
    fetch: () => Promise.reject(new Error("no network in the recorder")),
  });
}

const POSIX = "/data/provider-state/github";
const base = { inherited: {}, gitConfig: "parameters" as const, connected: true, app: true, toolDirectory: POSIX };
const cases: Case[] = [
  { ...base, name: "macOS, connected, parameters", platform: "darwin", environment: { CODEBOT_AGENT_DISPLAY: ":99" } },
  {
    ...base,
    name: "Linux display only (not connected)",
    platform: "linux",
    environment: { CODEBOT_AGENT_DISPLAY: ":99" },
    connected: false,
  },
  {
    ...base,
    name: "Linux display only (no GitHub App)",
    platform: "linux",
    environment: { CODEBOT_AGENT_DISPLAY: ":3" },
    app: false,
  },
  { ...base, name: "Linux, empty display", platform: "linux", environment: { CODEBOT_AGENT_DISPLAY: "" } },
  { ...base, name: "Windows ignores the display", platform: "win32", environment: { CODEBOT_AGENT_DISPLAY: ":1" } },
  { ...base, name: "nothing at all", platform: "darwin", environment: {}, connected: false },
  {
    ...base,
    name: "Linux, display and count form",
    platform: "linux",
    environment: { CODEBOT_AGENT_DISPLAY: ":1" },
    gitConfig: "count",
    inherited: { GIT_CONFIG_COUNT: "2", GH_CONFIG_DIR: "/home/o'brien/.config/gh" },
  },
  {
    ...base,
    name: "count form, bad count",
    platform: "darwin",
    environment: {},
    gitConfig: "count",
    inherited: { GIT_CONFIG_COUNT: "2x" },
  },
  {
    ...base,
    name: "count form, padded count",
    platform: "darwin",
    environment: {},
    gitConfig: "count",
    inherited: { GIT_CONFIG_COUNT: "007" },
  },
  {
    ...base,
    name: "parameters form keeps inherited parameters",
    platform: "darwin",
    environment: {},
    inherited: { GIT_CONFIG_PARAMETERS: "'core.askpass=' 'user.name=O'\\''Brien'", GH_CONFIG_DIR: "" },
  },
  {
    ...base,
    name: "parameters form, empty inherited parameters",
    platform: "darwin",
    environment: {},
    inherited: { GIT_CONFIG_PARAMETERS: "" },
  },
  {
    ...base,
    name: "Windows-style tool folder with a quote",
    platform: "win32",
    environment: {},
    toolDirectory: "C:\\Users\\o'b\\AppData\\provider-state\\github",
    gitConfig: "count",
  },
];

const recorded = cases.map((item) => ({
  ...item,
  expected: {
    ...agentDisplayEnvironment(item.platform, item.environment),
    ...service(item).agentEnvironment(item.inherited, item.gitConfig),
  },
}));
const target = resolve(import.meta.dir, "../fixtures/agent-environment.cases.json");
writeFileSync(target, `${JSON.stringify(recorded, null, 2)}\n`);
console.log(`recorded ${recorded.length} cases to ${target}`);
