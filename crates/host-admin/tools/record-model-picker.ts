// biome-ignore-all lint: recorder script, run by hand with bun.
// Records `ModelVisibility.picker`, `listings` and `kept` of src/main/model-visibility.ts (with the real
// `ModelReleaseCatalog` over a catalog file in a temporary cache folder) for `crates/host-admin/tests/picker_parity.rs`.
// Run from the repository root:
//   bun --preload ./crates/host-admin/tools/electron-stub.ts crates/host-admin/tools/record-model-picker.ts
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { Effect } from "effect";
import { ModelReleaseCatalog, ModelVisibility } from "../../../src/main/model-visibility";

const DAY = 24 * 60 * 60 * 1000;

/** A date `days` before the recording, as `YYYY-MM-DD` (the catalog's form). */
function ago(now: number, days: number): string {
  return new Date(now - days * DAY).toISOString().slice(0, 10);
}

interface PickerCase {
  name: string;
  catalog: unknown | string | null;
  hidden: unknown | null;
  models: Record<string, unknown>[];
  agents: Record<string, unknown>[];
  endpoints: Record<string, unknown>[];
}

function model(provider: string, id: string, extra: Record<string, unknown> = {}) {
  return { provider, id, name: id, ...extra };
}

function cases(now: number): PickerCase[] {
  const release = (days: number, family: string, extra: Record<string, unknown> = {}) => ({
    release_date: ago(now, days),
    family,
    ...extra,
  });
  const catalog = {
    anthropic: {
      models: {
        "claude-opus-4": release(400, "claude-opus"),
        "claude-opus-4-1": release(200, "claude-opus"),
        "claude-sonnet-4-5": release(3, "claude-sonnet", { limit: { context: 200000, output: 64000 } }),
        "claude-haiku-3": release(700, "claude-haiku", { status: "deprecated" }),
      },
    },
    openai: {
      models: {
        "gpt-5": release(150, "gpt"),
        "gpt-5.1": release(30, "gpt"),
        "gpt-5.1-codex": release(25, "gpt-codex"),
        "gpt-4o": release(500, "gpt-4o"),
        "gpt-image-1": release(10, "gpt-image", { modalities: { output: ["image"] } }),
        "o3-mini": release(300, "o", { tool_call: false }),
      },
    },
    google: {
      models: {
        "gemini-2.5-pro": release(160, "gemini-pro"),
        "gemini-3-pro": release(20, "gemini-pro"),
        "gemini-2.5-flash": release(150, "gemini-flash"),
        "gemini-1.5-flash": release(600, "gemini-flash"),
      },
    },
    opencode: {
      models: {
        "beam-free": release(40, ""),
        "big-pickle": release(60, ""),
        "glm-5.3-flash-free": release(5, "glm"),
      },
    },
    zai: { models: { "glm-4.6": release(90, "glm"), "glm-4.5": release(200, "glm") } },
    xai: {
      models: {
        "grok-4": release(100, "grok"),
        "grok-3": release(300, "grok"),
        "grok-code-fast-1": release(70, "grok-code"),
      },
    },
  };
  const claude = [
    model("claude", "claude-opus-4"),
    model("claude", "claude-opus-4-1"),
    model("claude", "claude-opus-4-5"),
    model("claude", "claude-sonnet-4-5"),
    model("claude", "claude-sonnet-4-5-20250929"),
    model("claude", "claude-haiku-3"),
    model("claude", "claude-haiku-3", { listing: "older" }),
  ];
  const codex = [
    model("codex", "gpt-5"),
    model("codex", "gpt-5.1"),
    model("codex", "gpt-5.1-codex"),
    model("codex", "gpt-5.2"),
    model("codex", "gpt-5.1/high"),
    model("codex", "gpt-4o"),
  ];
  const opencode = [
    "opencode/beam-free",
    "opencode/big-pickle",
    "opencode/glm-5.3-flash-free",
    "openai/gpt-5",
    "openai/gpt-5.1",
    "openai/gpt-5.1-codex",
    "openai/gpt-4o",
    "openai/gpt-image-1",
    "openai/o3-mini",
    "google/gemini-2.5-pro",
    "google/gemini-3-pro",
    "google/gemini-2.5-flash",
    "google/gemini-1.5-flash",
    "anthropic/claude-opus-4-1",
    "anthropic/claude-opus-4-5",
    "anthropic/claude-sonnet-4-5",
    "zai/glm-4.6",
    "zai/glm-4.5",
    "xai/grok-4",
    "xai/grok-3",
    "xai/grok-code-fast-1",
    "unknown/model-a",
    "my-llm/qwen3:8b",
    "my-llm/a=40b",
    "openai:gpt-5,fast",
  ].map((id) => model("opencode", id));
  const pi = [model("pi", "mine/qwen"), model("pi", "mine/b64:YSBi"), model("pi", "mine/other")];
  return [
    {
      name: "short lists, versions, hidden and used models",
      catalog,
      hidden: {
        version: 1,
        providers: { claude: { hidden: ["claude-opus-4", "claude-opus-4-1"] }, codex: { hidden: ["gpt-4o"] } },
      },
      models: [...claude, ...codex],
      agents: [
        { id: "a1", provider: "claude", model: "claude-opus-4" },
        {
          id: "a2",
          provider: "codex",
          model: "gpt-5",
          usageLimitReturn: { provider: "claude", model: "claude-haiku-3" },
          pendingRuntime: null,
          backupModels: { order: [{ provider: "codex", model: "gpt-5.2" }] },
        },
      ],
      endpoints: [],
    },
    {
      name: "a long list of many services",
      catalog,
      hidden: null,
      models: opencode,
      agents: [{ id: "a1", provider: "opencode", model: "openai/gpt-4o" }],
      endpoints: [
        { id: "my-llm", harness: "opencode", models: [{ id: "qwen3:8b" }, { id: "a@b" }] },
        { id: "mine", harness: "pi", models: [{ id: "qwen" }, { id: "a b" }] },
      ],
    },
    {
      name: "custom pi endpoints",
      catalog,
      hidden: { version: 1, providers: { pi: { hidden: ["mine/other", 5] } } },
      models: pi,
      agents: [],
      endpoints: [{ id: "mine", harness: "pi", models: [{ id: "qwen" }, { id: "a b" }] }],
    },
    {
      name: "no catalog file",
      catalog: null,
      hidden: null,
      models: [...claude, ...codex.slice(0, 3)],
      agents: [],
      endpoints: [],
    },
    {
      name: "damaged catalog file",
      catalog: "{ not json",
      hidden: "{ damaged",
      models: [...claude],
      agents: [],
      endpoints: [],
    },
  ];
}

const now = Date.now();
const records = [];
for (const testCase of cases(now)) {
  const root = mkdtempSync(join(tmpdir(), "codebot-model-picker-"));
  try {
    const cache = join(root, "cache");
    if (testCase.catalog !== null) {
      mkdirSync(join(cache, "opencode"), { recursive: true });
      const text = typeof testCase.catalog === "string" ? testCase.catalog : JSON.stringify(testCase.catalog);
      writeFileSync(join(cache, "opencode", "models.json"), text);
    }
    const path = join(root, "codebot-model-visibility-v1.json");
    if (testCase.hidden !== null)
      writeFileSync(path, typeof testCase.hidden === "string" ? testCase.hidden : JSON.stringify(testCase.hidden));
    const visibility = new ModelVisibility({
      path,
      catalog: new ModelReleaseCatalog({ XDG_CACHE_HOME: cache }, join(root, "home")),
      listModels: () => testCase.models as never,
      listAgents: () => testCase.agents as never,
      customEndpoints: () => testCase.endpoints as never,
      modelsChanged: () => {},
    });
    await Effect.runPromise(visibility.load().pipe(Effect.orElseSucceed(() => undefined)));
    const picker = await Effect.runPromise(visibility.picker(testCase.models as never));
    const listings = await Effect.runPromise(visibility.listings());
    const kept = await Effect.runPromise(visibility.kept());
    records.push({ ...testCase, now, picker, listings, kept });
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
}

const out = resolve("crates/host-admin/tests/fixtures/model-picker-cases.json");
// `JSON.stringify` drops the `listing: undefined` of a used older model, as the IPC answer does.
writeFileSync(out, `${JSON.stringify(records, null, 2)}\n`);
console.log(`wrote ${records.length} cases to ${out}`);
