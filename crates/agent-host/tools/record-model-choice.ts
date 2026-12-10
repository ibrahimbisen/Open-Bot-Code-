// biome-ignore-all lint: fixture recorder script, run by hand with bun; it feeds loose JSON to the code under test.
// Model choice recorder (AGENT-PROV). Records tests/fixtures/model-choice.json from the REAL TypeScript functions that
// pick the model of a new agent: creationModel, modelUnavailableError (through creationModel), startingChoice,
// runnableStartingChoice, newAgentModel, startingModel, newAgentStartingModel, developmentStartingModel,
// providerCanRun and providerNotReadyText. The Rust replay in tests/model_choice.rs runs every case on
// `codebot_agent_host::providers::model_choice`. Each case keeps its inputs and `result` or `error` (the message).
// Run from the repo root:  bun crates/agent-host/tools/record-model-choice.ts
import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const choice = await import("../../../src/backend/agent/model-choice");
const tools = await import("../../../src/backend/agent/model-tools");
const { newAgentModel } = await import("../../../packages/contracts/src/agent-providers");
const { developmentStartingModel } = await import("../../../packages/contracts/src/development-defaults");

const out = join(dirname(fileURLToPath(import.meta.url)), "..", "tests", "fixtures");
mkdirSync(out, { recursive: true });

const model = (provider: string, id: string, efforts = ["low", "medium", "high"], effort = "low") => ({
  provider,
  id,
  name: `${id} name`,
  description: "",
  defaultReasoningEffort: effort,
  supportedReasoningEfforts: efforts,
});

const MODEL_SETS: Record<string, any[]> = {
  empty: [],
  full: [
    model("codex", "gpt-6-luna"),
    model("codex", "gpt-6-mini"),
    model("claude", "claude-sonnet-5"),
    model("claude", "claude-opus-5-5[1m]"),
    model("claude", "claude-opus-5-5"),
    model("claude", "claude-haiku-5-5", ["low", "high"]),
    model("grok", "grok-4.7"),
    model("opencode", "opencode/other"),
    model("opencode", "opencode/beam-free", ["medium"], "medium"),
    model("acp", "myagent/model-a"),
    model("acp", "other/model-b"),
    model("deepseek", "deepseek-v4-pro"),
  ],
  claudeFamily: [
    model("claude", "claude-sonnet-5"),
    model("claude", "claude-opus-4-1"),
    model("claude", "claude-opus-5-5[1m]"),
    model("codex", "gpt-6-mini"),
  ],
  noDefaults: [model("grok", "grok-other"), model("cursor", "cursor-1"), model("hermes", "hermes-1")],
  development: [
    model("opencode", "opencode/beam-free", ["low"], "low"),
    model("codex", "gpt-6-luna"),
    model("claude", "claude-haiku-5-5", ["low"], "low"),
  ],
};

const row = (id: string, state: string, more: Record<string, unknown> = {}) => ({ id, state, ...more });
const STATUS_SETS: Record<string, any[]> = {
  none: [],
  allAvailable: ["codex", "claude", "grok", "opencode", "acp", "deepseek", "cursor", "hermes"].map((id) =>
    row(id, "available"),
  ),
  mixed: [
    row("codex", "sign-in-required"),
    row("claude", "available"),
    row("grok", "not-installed"),
    row("opencode", "outdated"),
    row("acp", "error", { lastError: "custom agent failed" }),
    row("deepseek", "checking"),
    row("cursor", "not-started"),
    row("hermes", "available", { off: true }),
  ],
  claudeOff: [row("codex", "available"), row("claude", "available", { off: true }), row("grok", "error")],
  listsEmpty: [
    row("codex", "available", { lastError: "the list failed" }),
    row("claude", "available", { lastError: "" }),
    row("grok", "available"),
    row("acp", "available"),
  ],
};

const PREFERENCES = [
  { provider: "codex", model: null },
  { provider: "codex", model: "gpt-6-mini" },
  { provider: "claude", model: null },
  { provider: "claude", model: "claude-sonnet-5" },
  { provider: "grok", model: "missing" },
  { provider: "opencode", model: null },
  { provider: "cursor", model: null },
];

const AVAILABLE_SETS: Record<string, string[]> = {
  none: [],
  claude: ["claude"],
  claudeOpencode: ["claude", "opencode"],
  opencode: ["opencode"],
  many: ["codex", "grok", "cursor", "deepseek", "hermes"],
};

const INPUTS = [
  {},
  { provider: "claude" },
  { provider: "codex" },
  { provider: "grok" },
  { provider: "kimi" },
  { provider: "acp" },
  { model: "gpt-6-luna" },
  { model: "claude-opus-5-5" },
  { model: "missing-model" },
  { provider: "claude", model: "claude-sonnet-5" },
  { provider: "claude", model: "gpt-6-luna" },
  { provider: "codex", model: "missing-model" },
  { provider: "grok", model: "grok-9" },
  { provider: "opencode", model: "opencode/none" },
  { provider: "acp", model: "myagent/model-z" },
  { provider: "acp", model: "newagent/model-z" },
  { provider: "acp", model: "plain-model" },
  { provider: "hermes", model: "hermes-2" },
  { provider: "deepseek", model: "x" },
  { provider: "cursor", model: "cursor-2" },
  { provider: "mistral", model: "m" },
];

const run = (work: () => unknown) => {
  try {
    const result = work();
    return { result: result === undefined ? null : result };
  } catch (error: any) {
    return { error: error.message };
  }
};

const creation = [];
for (const [models, modelSet] of Object.entries(MODEL_SETS))
  for (const [statuses, statusSet] of Object.entries(STATUS_SETS))
    for (const input of INPUTS)
      creation.push({ models, statuses, input, ...run(() => choice.creationModel(input as any, modelSet, statusSet)) });

const starting = [];
for (const [models, modelSet] of Object.entries(MODEL_SETS))
  for (const preference of PREFERENCES)
    for (const developmentDefaults of [false, true])
      for (const [available, availableSet] of Object.entries(AVAILABLE_SETS)) {
        const context = { developmentDefaults, providerAvailable: (provider: string) => availableSet.includes(provider) };
        for (const [statuses, statusSet] of Object.entries(STATUS_SETS)) {
          starting.push({
            models,
            preference,
            developmentDefaults,
            available,
            statuses,
            starting: run(() => choice.startingChoice(modelSet, preference as any, context)),
            runnable: run(() => choice.runnableStartingChoice(modelSet, preference as any, statusSet, context)),
          });
        }
      }

const PROVIDERS = ["codex", "claude", "grok", "opencode", "acp", "deepseek", "cursor", "hermes", "kimi"];
const perProvider = [];
for (const [models, modelSet] of Object.entries(MODEL_SETS))
  for (const provider of PROVIDERS)
    for (const preference of PREFERENCES)
      perProvider.push({
        models,
        provider,
        preference,
        newAgentModel: newAgentModel(provider as any, modelSet) ?? null,
        startingModel: choice.startingModel(provider as any, modelSet, preference as any),
        newAgentStartingModel: choice.newAgentStartingModel(provider as any, modelSet, preference as any),
      });

const development = [];
for (const [models, modelSet] of Object.entries(MODEL_SETS))
  for (const enabled of [false, true])
    for (const [available, availableSet] of Object.entries(AVAILABLE_SETS))
      development.push({
        models,
        enabled,
        available,
        result: developmentStartingModel({
          enabled,
          models: modelSet,
          providerAvailable: (provider) => availableSet.includes(provider),
        }),
      });

const runnable = [];
for (const [statuses, statusSet] of Object.entries(STATUS_SETS))
  for (const provider of PROVIDERS)
    runnable.push({
      statuses,
      provider,
      canRun: tools.providerCanRun(provider as any, statusSet),
      notReady: tools.providerNotReadyText("the-model", "The Provider", statusSet.find((entry) => entry.id === provider)),
    });

const fixture = {
  modelSets: MODEL_SETS,
  statusSets: STATUS_SETS,
  availableSets: AVAILABLE_SETS,
  creation,
  starting,
  perProvider,
  development,
  runnable,
};
const target = join(out, "model-choice.json");
writeFileSync(target, `${JSON.stringify(fixture, null, 1)}\n`);
process.stdout.write(
  `creation ${creation.length}, starting ${starting.length}, perProvider ${perProvider.length}, development ${development.length}, runnable ${runnable.length} -> ${target}\n`,
);
