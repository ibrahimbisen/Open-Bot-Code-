// biome-ignore-all lint: fixture recorder, run by hand with tsx.
import { writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { decodeProviderModelSources, withModelSources } from "../../../packages/contracts/src/ipc-agent-status";
import { decodeSignInRelayFlow, decodeSignInRelayStatus } from "../../../packages/contracts/src/ipc-mcp-servers";
import {
  decodeCustomProviderResult,
  decodeCustomProviderSummaries,
  decodeHostProviderAccountModels,
  decodeHostProviderAccountPools,
  decodeHostProviderAccounts,
  decodeHostProviderAccountUsage,
  decodeProviderAccountCodeLoginStart,
  decodeProviderAccountCodeLoginStatus,
  decodeProviderApiKeyStatus,
  decodeProviderCodeLoginStart,
  decodeProviderHostSignInStatus,
  decodeProviderRuntimeSnapshot,
  decodeProviderRuntimeSnapshotV8,
  withHostProviderAccountModels,
} from "../../../packages/contracts/src/ipc-provider-admin";
import { decodeLiveVoiceAccount } from "../../../packages/contracts/src/team-protocol/live-voice-account-v1";
import {
  decodeAgentStatusFromHost,
  decodeHostDefaultProviderFromHost,
  decodeProviderUsageResetOutcomeFromHost,
  decodeProviderUsageResetsFromHost,
  decodeProviderUseFromHost,
} from "../../../src/main/remote-agent-decoding";

const out =
  process.argv[2] ?? join(dirname(fileURLToPath(import.meta.url)), "../tests/fixtures/contract-decoders.json");

const decoders: Record<string, (value: unknown) => unknown> = {
  decodeProviderCodeLoginStart,
  decodeProviderAccountCodeLoginStart,
  decodeProviderAccountCodeLoginStatus,
  decodeProviderHostSignInStatus,
  decodeHostProviderAccounts,
  decodeHostProviderAccountModels,
  decodeHostProviderAccountPools,
  decodeHostProviderAccountUsage,
  decodeProviderUsageResetsFromHost,
  decodeProviderUsageResetOutcomeFromHost,
  decodeProviderApiKeyStatus,
  decodeProviderRuntimeSnapshot,
  decodeProviderRuntimeSnapshotV8,
  decodeCustomProviderSummaries,
  decodeCustomProviderResult,
  decodeLiveVoiceAccount,
  decodeHostDefaultProviderFromHost,
  decodeProviderUseFromHost,
  decodeSignInRelayFlow,
  decodeSignInRelayStatus,
  decodeAgentStatusFromHost,
  decodeProviderModelSources,
};

const row = { phase: "ready", progress: null, message: null, version: "1.2.3" };
const rowV8 = (id: string) => ({ id, ...row });
const account = { id: "default", label: null, email: null, state: "connected", message: null };
const model = {
  id: "gpt-5",
  name: "GPT-5",
  description: "",
  defaultReasoningEffort: "low",
  supportedReasoningEfforts: ["low", "high"],
};
const agentStatus = {
  phase: "ready",
  cliVersion: null,
  auth: { kind: "unknown" },
  capabilities: { chat: "ready", browser: "ready", computerUse: "unavailable" },
  providers: [{ id: "codex", state: "available", version: "1.0.0", message: null }],
  message: null,
  fullAccess: true,
};
const summary = {
  id: "acme",
  name: "Acme",
  baseUrl: "https://acme.test/v1",
  hasApiKey: true,
  models: [{ id: "m", name: "M" }],
};

const inputs: Record<string, unknown[]> = {
  decodeProviderCodeLoginStart: [
    { kind: "connected", extra: 1 },
    { expiresAt: 5, verificationUrl: "https://x.test/a", userCode: "AB", kind: "code" },
    {
      kind: "code",
      userCode: "AB",
      verificationUrl: "https://x.test/a",
      verificationUrlComplete: "https://x.test/a?c=AB",
      expiresAt: 5,
    },
    {
      kind: "code",
      userCode: "AB",
      verificationUrl: "https://x.test/a",
      verificationUrlComplete: "http://x.test",
      expiresAt: 5,
    },
    { kind: "paste", verificationUrl: "https://x.test/p", expiresAt: 9, userCode: "ignored" },
    { kind: "link", verificationUrl: "https://x.test/l", expiresAt: 9 },
    { kind: "code", verificationUrl: "http://x.test", expiresAt: 5, userCode: "A" },
    { kind: "code", verificationUrl: "https://x.test", expiresAt: "5", userCode: "A" },
    { kind: "code", verificationUrl: "https://x.test", expiresAt: 5 },
    { kind: "other", verificationUrl: "https://x.test", expiresAt: 5 },
    null,
    [],
  ],
  decodeProviderAccountCodeLoginStart: [
    { accountId: "default", start: { kind: "connected" } },
    { accountId: "a0123456789abcdef", start: { kind: "link", verificationUrl: "https://x.test/l", expiresAt: 1 } },
    { accountId: "Bad Id", start: { kind: "connected" } },
    { accountId: "default" },
  ],
  decodeProviderAccountCodeLoginStatus: [
    { result: null },
    { result: { error: null, x: 1 } },
    { result: { error: "nope" } },
    { result: { error: "x".repeat(2001) } },
    { result: {} },
    {},
  ],
  decodeProviderHostSignInStatus: [
    { tabId: null, result: null },
    { tabId: "t1", result: { error: "bad" } },
    { result: null },
    { tabId: "t".repeat(129), result: null },
    { tabId: null, result: { error: 5 } },
    { tabId: null },
  ],
  decodeHostProviderAccounts: [
    {
      providers: [
        { provider: "codex", accounts: [account] },
        { provider: "future", accounts: [] },
      ],
      agents: [{ agentId: "a1", accountId: "default" }],
    },
    { providers: [{ provider: "future", accounts: [{ bad: true }] }], agents: [] },
    { providers: [], agents: [{ agentId: "", accountId: "default" }] },
    { providers: [] },
  ],
  decodeHostProviderAccountModels: [
    {
      providers: [
        {
          provider: "codex",
          accounts: [
            {
              accountId: "default",
              models: [
                { ...model, supportedReasoningEfforts: ["low", "weird"] },
                { id: "", supportedReasoningEfforts: [] },
              ],
            },
          ],
        },
        { provider: "future", accounts: [{ junk: 1 }] },
      ],
    },
    { providers: [{ provider: "codex", accounts: [{ accountId: "default", models: [{ id: "x" }] }] }] },
    { providers: [{ provider: "codex", accounts: [{ accountId: "default" }] }] },
    {},
  ],
  decodeHostProviderAccountPools: [
    {
      pools: [
        { provider: "codex", leftOut: ["a0123456789abcdef"], inUse: "default", other: 1 },
        { provider: "future", leftOut: [], inUse: null },
      ],
    },
    { pools: [{ provider: "codex", leftOut: [] }] },
    { pools: [{ provider: "codex", leftOut: [], inUse: "a0123456789abcdeg" }] },
    { pools: [{ provider: "codex", leftOut: ["Bad Id"], inUse: null }] },
    { pools: null },
  ],
  decodeHostProviderAccountUsage: [
    {
      limits: [
        {
          id: "codex",
          accountId: "default",
          primary: { usedPercent: 10, windowDurationMins: 300, resetsAt: 5 },
          secondary: null,
        },
      ],
    },
    { limits: [{ id: "codex", primary: null, secondary: null }] },
    {
      limits: [
        {
          id: "codex",
          accountId: "default",
          primary: { usedPercent: 10, windowDurationMins: 1.5, resetsAt: null },
          secondary: null,
        },
      ],
    },
    { limits: [] },
    {},
  ],
  decodeProviderUsageResetsFromHost: [
    {
      accounts: [
        { provider: "codex", accountId: "default", available: 2, extra: 1 },
        { provider: "future", accountId: "a0123456789abcdef", available: 0 },
      ],
    },
    { accounts: [{ provider: "codex", accountId: "default", available: -1 }] },
    { accounts: [{ provider: "codex", accountId: "default", available: 1.5 }] },
    { accounts: null },
    [],
  ],
  decodeProviderUsageResetOutcomeFromHost: [{ outcome: "reset" }, { outcome: "noCredit" }, { outcome: "other" }, {}],
  decodeProviderApiKeyStatus: [
    { status: "saved" },
    { status: "missing" },
    { status: "unreadable" },
    { status: "lost" },
    null,
  ],
  decodeProviderRuntimeSnapshot: [
    { revision: 3, providers: { codex: row, claude: row, grok: row, opencode: row }, toolRuntimes: { bun: row } },
    {
      revision: 4,
      providers: {
        codex: row,
        claude: row,
        grok: row,
        opencode: row,
        pi: { ...row, availableVersion: "2" },
        hermes: row,
      },
      toolRuntimes: { bun: { ...row, availableVersion: null } },
    },
    { revision: 3, providers: { codex: row, claude: row, grok: row }, toolRuntimes: { bun: row } },
    {
      revision: 3,
      providers: { codex: { ...row, phase: "lost" }, claude: row, grok: row, opencode: row },
      toolRuntimes: { bun: row },
    },
    { revision: "3", providers: {}, toolRuntimes: {} },
  ],
  decodeProviderRuntimeSnapshotV8: [
    {
      revision: 3,
      providers: [rowV8("codex"), rowV8("claude"), rowV8("grok"), rowV8("opencode"), rowV8("muse")],
      toolRuntimes: [rowV8("bun")],
    },
    { revision: 3, providers: [rowV8("codex"), rowV8("codex")], toolRuntimes: [rowV8("bun")] },
    { revision: 3, providers: {}, toolRuntimes: [] },
  ],
  decodeCustomProviderSummaries: [
    [summary, { ...summary, id: "b", headerNames: ["X-Key"], harness: "pi" }],
    [{ ...summary, apiKey: "secret" }],
    [{ ...summary, id: "Bad" }],
    [{ ...summary, harness: "other" }],
    {},
  ],
  decodeCustomProviderResult: [
    { providers: [summary], restart: "restarted" },
    { providers: [], restart: "skipped-busy" },
    { providers: [], restart: "later" },
    { restart: "restarted" },
  ],
  decodeLiveVoiceAccount: [{ accountId: null }, { accountId: "default" }, { accountId: "Bad Id" }, {}],
  decodeHostDefaultProviderFromHost: [
    { provider: "codex", model: "gpt-5" },
    { provider: "codex", model: null },
    { provider: null, model: null },
    { provider: "future", model: "x" },
    { provider: 5, model: null },
    { model: null },
    { provider: "codex" },
    { provider: "codex", model: "" },
  ],
  decodeProviderUseFromHost: [{ off: ["codex", "future", 5] }, { off: [] }, { off: null }, {}],
  decodeSignInRelayFlow: [{ flowId: "f1", x: 1 }, { flowId: "" }, { flowId: 5 }, {}],
  decodeSignInRelayStatus: [
    { authorizeUrl: null, callback: null, result: null },
    { authorizeUrl: "https://a.test/x", callback: { port: 1455, path: "/cb", state: "s" }, result: null },
    { authorizeUrl: null, callback: null, result: { toolCount: 3, error: null } },
    { authorizeUrl: null, callback: { port: 0, path: "/cb", state: null }, result: null },
    { authorizeUrl: null, callback: null, result: { toolCount: 1.5, error: null } },
    { authorizeUrl: null, callback: null },
  ],
  decodeAgentStatusFromHost: [
    agentStatus,
    { ...agentStatus, fullAccess: false },
    { ...agentStatus, phase: "busy" },
    {
      ...agentStatus,
      providers: [
        {
          id: "codex",
          state: "available",
          version: null,
          message: null,
          accounts: [account],
          accountPool: { leftOut: [], inUse: null },
        },
      ],
    },
    {
      ...agentStatus,
      providers: [
        { id: "codex", state: "available", version: null, message: null, modelSource: { kind: "provider", name: "" } },
      ],
    },
  ],
  decodeProviderModelSources: [
    {
      sources: [
        { provider: "codex", source: { kind: "provider", name: "OpenAI", x: 1 } },
        { provider: "claude", source: { kind: "catalog", y: 2 } },
      ],
    },
    { sources: [{ provider: "codex", source: { kind: "provider", name: " " } }] },
    { sources: [{ provider: "codex", source: { kind: "other" } }] },
    {},
  ],
};

function attempt(run: () => unknown): { ok: unknown } | { error: string } {
  try {
    const value = run();
    return { ok: value === undefined ? null : JSON.parse(JSON.stringify(value)) };
  } catch (error) {
    return { error: error instanceof Error ? error.message : String(error) };
  }
}

const cases: { decoder: string; input: unknown; expected: unknown }[] = [];
for (const [name, list] of Object.entries(inputs)) {
  const decode = decoders[name];
  if (!decode) throw new Error(`no decoder ${name}`);
  for (const input of list) cases.push({ decoder: name, input, expected: attempt(() => decode(input)) });
}

const accounts = decodeHostProviderAccounts(inputs.decodeHostProviderAccounts?.[0]);
const models = decodeHostProviderAccountModels({
  providers: [
    {
      provider: "codex",
      accounts: [{ accountId: "default", models: [{ ...model, supportedReasoningEfforts: ["low", "weird"] }] }],
    },
    { provider: "future", accounts: [{ junk: 1 }] },
  ],
});
const sources = decodeProviderModelSources(inputs.decodeProviderModelSources?.[0]);
const merges = {
  withHostProviderAccountModels: { accounts, models, expected: withHostProviderAccountModels(accounts, models) },
  withModelSources: { status: agentStatus, sources, expected: withModelSources(agentStatus as never, sources) },
};

writeFileSync(out, `${JSON.stringify({ cases, merges }, null, 1)}\n`);
console.log(`${cases.length} cases`);
