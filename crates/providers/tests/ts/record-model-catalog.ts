// Records ModelCatalog.read / refresh results of the TypeScript catalog into
// tests/fixtures/model-catalog.cases.json (inputs and expected outputs for models.rs).
// Run: bun crates/providers/tests/ts/record-model-catalog.ts
import { writeFileSync } from "node:fs";
import { resolve } from "node:path";
import { Effect } from "effect";
import type { AgentClient, AgentProvider } from "../../../../src/backend/agent-client";
import { ModelCatalog } from "../../../../src/backend/agent/model-catalog";
import { FALLBACK_MODELS } from "../../../../src/backend/agent/provider-models";
import { decodeModelListResponse } from "../../../../src/backend/protocol";
import { requireProviderDriver } from "../../../../src/backend/provider-drivers";

type Page = Record<string, unknown>;
interface Case {
  name: string;
  provider: AgentProvider;
  /** Pages the CLI answers in order; an Error text makes that request fail. */
  pages: Array<Page | { fail: string }>;
  signedOut?: boolean;
  noClient?: boolean;
}

const effortOptions = (...names: string[]) => names.map((reasoningEffort) => ({ reasoningEffort }));

const cases: Case[] = [
  {
    name: "codex: live list merged with fallback metadata, tiers, older listing, paging",
    provider: "codex",
    pages: [
      {
        nextCursor: "c1",
        data: [
          { model: "gpt-5.6-sol", displayName: "GPT-5.6 Sol", defaultReasoningEffort: "high", supportedReasoningEfforts: effortOptions("low", "high", "bogus"), serviceTiers: [{ id: "priority", name: "Fast" }, { id: "ultra", name: "UltraFast" }] },
          { model: "gpt-5.5", displayName: "GPT-5.5", upgrade: "gpt-5.6-sol", supportedReasoningEfforts: [] },
          { model: "  gpt-5.4  ", hidden: true, additionalSpeedTiers: ["fast"] },
        ],
      },
      {
        data: [
          { model: "bad model id!" },
          { model: "", displayName: "empty" },
          { model: "gpt-new", reasoningEffortConfigurable: false, defaultReasoningEffort: "nonsense", upgrade: "gpt-new" },
          { model: "gpt-5.6-sol", displayName: "Duplicate wins" },
          { model: "gpt-5.3", upgrade: "gpt-hidden-target" },
          { model: "gpt-hidden-target", hidden: true },
        ],
      },
    ],
  },
  {
    name: "codex: repeated cursor fails",
    provider: "codex",
    pages: [{ nextCursor: "same", data: [{ model: "a" }] }, { nextCursor: "same", data: [{ model: "b" }] }],
  },
  {
    name: "codex: empty list keeps the list empty (no fallback)",
    provider: "codex",
    pages: [{ data: [] }],
  },
  {
    name: "codex: request failure falls back to previous (built-in) models",
    provider: "codex",
    pages: [{ fail: "boom" }],
  },
  {
    name: "claude: names from ids, leading model first, tiers",
    provider: "claude",
    pages: [
      {
        data: [
          { model: "claude-sonnet-5", displayName: "ignored for name" },
          { model: "claude-opus-5-5", displayName: "Opus" },
          { model: "claude-opus-5-5[1m]", serviceTiers: [{ id: "fast", name: "fast" }] },
          { model: "claude-haiku-4-5-20251001" },
          { model: "claude-weird" },
        ],
      },
    ],
  },
  {
    name: "opencode: free models ranked, steering, version order",
    provider: "opencode",
    pages: [
      {
        steersTurns: true,
        data: [
          { model: "opencode-go/kimi-k2", displayName: "Kimi K2" },
          { model: "other/foo-3b", displayName: "Foo 3B" },
          { model: "opencode/glm-5.3-flash-free", displayName: "GLM-5.3-Flash Free" },
          { model: "opencode/big-pickle", displayName: "Big Pickle" },
          { model: "opencode/beam-free", displayName: "Beam Free" },
          { model: "opencode/other-free", displayName: "Other Free" },
          { model: "zed/model-2.10", displayName: "Model 2.10" },
          { model: "zed/model-2.9", displayName: "Model 2.9" },
        ],
      },
    ],
  },
  {
    name: "opencode: empty list uses the free fallback",
    provider: "opencode",
    pages: [{ data: [] }],
  },
  {
    name: "opencode: failure uses the free fallback",
    provider: "opencode",
    pages: [{ fail: "no server" }],
  },
  {
    name: "opencode: signed out without a client is hidden",
    provider: "opencode",
    pages: [],
    signedOut: true,
    noClient: true,
  },
  {
    name: "antigravity: own order kept",
    provider: "antigravity",
    pages: [{ data: [{ model: "gemini-3-pro", displayName: "Gemini 3 Pro" }, { model: "gemini-2-flash", displayName: "Gemini 2 Flash" }, { model: "gemini-3-flash", displayName: "Gemini 3 Flash" }] }],
  },
  {
    name: "grok: sorted by version, name fallbacks, name length cap",
    provider: "grok",
    pages: [{ data: [{ model: "grok-3" }, { model: "grok-4", displayName: `G${"x".repeat(200)}` }, { model: "grok-code" }] }],
  },
  {
    name: "acp: steersTurns on the response",
    provider: "acp",
    pages: [{ steersTurns: true, data: [{ model: "fake/default", displayName: "Fake" }] }],
  },
];

function fakeClient(provider: AgentProvider, pages: Case["pages"]): AgentClient {
  let index = 0;
  return {
    provider,
    request: (_method: string, _params: unknown, decoder: (value: unknown) => unknown) => {
      const page = pages[index++] ?? { data: [] };
      if ("fail" in page) return Effect.fail({ cause: new Error(String(page.fail)) });
      return Effect.sync(() => decoder(page));
    },
  } as unknown as AgentClient;
}

const out = [];
for (const test of cases) {
  const client = fakeClient(test.provider, test.pages);
  const catalog = new ModelCatalog({
    client: (provider) => (provider === test.provider && !test.noClient ? client : undefined),
    isSignedOut: () => test.signedOut ?? false,
    requestTimeoutMs: 5000,
    recordProviderError: () => undefined,
    startSettingsChanged: () => Effect.void,
  });
  const driver = requireProviderDriver(test.provider);
  const readResult = await Effect.runPromise(
    Effect.result(catalog.read(fakeClient(test.provider, test.pages), driver.catalog ?? {})),
  );
  const refreshed = await Effect.runPromise(catalog.refresh());
  void refreshed;
  out.push({
    name: test.name,
    provider: test.provider,
    pages: test.pages,
    signedOut: test.signedOut ?? false,
    noClient: test.noClient ?? false,
    read:
      readResult._tag === "Success"
        ? { models: readResult.success.models, listed: readResult.success.listed }
        : { error: String((readResult.failure as { cause?: Error }).cause?.message ?? readResult.failure) },
    refresh: catalog.list().filter((model) => model.provider === test.provider),
    fresh: refreshed.fresh.has(test.provider),
    failed: refreshed.failed.has(test.provider),
  });
}
const outPath = resolve(import.meta.dirname, "../fixtures/model-catalog.cases.json");
writeFileSync(outPath, `${JSON.stringify({ fallbackModels: FALLBACK_MODELS, cases: out }, null, 1)}\n`);
console.log(`${out.length} cases`);
