// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: JSON from the Rust host and SDK option objects have no static type; shapes are checked by the tests.
// Diffs the environment the app builds for Claude (`claudeAgentEnvironment` in provider-drivers.ts) with the Rust port.
// The TS function is private, so the test builds the real Claude client from the real driver with a stub client class
// that records the constructor argument.
import { existsSync } from "node:fs";
import { afterAll, beforeAll, describe, expect, it, vi } from "vitest";
import { resolveClaudeHostBinary } from "./claude";
import { RustBridgeClient } from "./client";

const captured = vi.hoisted(() => ({
  environment: undefined as undefined | ((inherited?: NodeJS.ProcessEnv) => Record<string, string>),
}));
// biome-ignore lint/plugin: JSON from the Rust host / SDK options has no static type; shapes are checked by the tests.
vi.mock("../../backend/claude-client", () => ({
  ClaudeAgentClient: class {
    constructor(...args: unknown[]) {
      captured.environment = args[9] as typeof captured.environment;
    }
  },
}));

const readCaptured = () => captured.environment;
const hostBinary = resolveClaudeHostBinary();
// The first import of provider-drivers loads most of the backend and can be slow on a busy machine.
vi.setConfig({ testTimeout: 60_000 });

describe.skipIf(!existsSync(hostBinary))("Rust agent environment equals claudeAgentEnvironment", () => {
  let bridge: RustBridgeClient;
  beforeAll(async () => {
    bridge = new RustBridgeClient({ command: hostBinary, stopGraceMs: 500 });
    await bridge.start();
  });
  afterAll(async () => {
    await bridge.stop();
  });

  const cases: {
    name: string;
    ttl: string;
    window: number | null;
    account?: Record<string, string>;
    provider?: Record<string, string>;
    inherited?: Record<string, string>;
  }[] = [
    { name: "defaults", ttl: "5m", window: null },
    { name: "one hour cache and compact window", ttl: "1h", window: 150_000 },
    {
      name: "custom gateway skips the subagent model",
      ttl: "5m",
      window: null,
      provider: { ANTHROPIC_BASE_URL: "http://gw" },
    },
    {
      name: "user chose the subagent model and effort",
      ttl: "1h",
      window: 100,
      inherited: { CLAUDE_CODE_SUBAGENT_MODEL: "sonnet", CLAUDE_CODE_SUBAGENT_EFFORT: "low" },
    },
    {
      name: "account and provider values win",
      ttl: "5m",
      window: null,
      account: { CLAUDE_CONFIG_DIR: "/a", CLAUDE_CODE_SUBAGENT_EFFORT: "high" },
      provider: { ANTHROPIC_API_KEY: "k" },
    },
  ];

  for (const c of cases) {
    it(c.name, async () => {
      const { BUILT_IN_PROVIDER_DRIVERS, NO_PROVIDER_CREDENTIALS } = await import("../../backend/provider-drivers");
      const driver = BUILT_IN_PROVIDER_DRIVERS.find((d) => d.id === "claude");
      if (!driver) throw new Error("no claude driver");
      captured.environment = undefined;
      const context = {
        ...NO_PROVIDER_CREDENTIALS,
        promptCacheTtl: () => c.ttl,
        claudeCompactWindow: () => c.window,
        ...(c.provider ? { providerEnvironment: () => c.provider } : {}),
        ...(c.account ? { accountEnvironment: c.account } : {}),
      } as never;
      driver.createClient({ executable: "claude", source: "path" } as never, 1000, context, undefined as never);
      const environment = readCaptured();
      if (!environment) throw new Error("the driver passed no environment function");
      const inherited = c.inherited ?? {};
      const expected = environment(inherited);
      const rust = await bridge.request("claude:agentEnvironment", {
        inherited: c.inherited ?? {},
        // what `{...environment?.(inherited, "count"), ...providerEnvironment("claude")}` yields before the defaults
        own: { ...c.account, ...c.provider },
        promptCacheTtl: c.ttl,
        compactWindow: c.window,
      });
      expect(rust).toEqual(expected);
    });
  }
});
