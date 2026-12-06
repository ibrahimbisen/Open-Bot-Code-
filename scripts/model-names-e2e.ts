import assert from "node:assert/strict";
import { mkdir, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { type AgentModelOption, parseProviderModelNameChange } from "@codebot/contracts/ipc";
import { runCauseEffect } from "../src/backend/effect-boundary";
import { ModelNames } from "../src/main/model-names";
import { ModelReleaseCatalog, ModelVisibility } from "../src/main/model-visibility";

const OUT = resolve(import.meta.dirname, "../.codebot-build/model-names-e2e");

function model(provider: AgentModelOption["provider"], id: string, name: string): AgentModelOption {
  return {
    provider,
    id,
    name,
    description: "",
    defaultReasoningEffort: "medium",
    supportedReasoningEfforts: ["medium"],
  };
}

const MODELS: AgentModelOption[] = [
  model("claude", "claude-haiku-4-5", "Claude Haiku 4.5"),
  model("claude", "claude-opus-4-5", "Claude Opus 4.5"),
  model("opencode", "opencode/big-pickle", "OpenCode Zen/Big Pickle"),
  model("opencode", "opencode/big-pickle/high", "OpenCode Zen/Big Pickle (high)"),
  model("openrouter", "anthropic/claude-sonnet-4.5", "Anthropic: Claude Sonnet 4.5"),
];

const checks: { name: string; passed: boolean }[] = [];

function check(name: string, run: () => void): void {
  run();
  checks.push({ name, passed: true });
}

async function main(): Promise<void> {
  const root = await mkdtemp(join(tmpdir(), "codebot-model-names-e2e-"));
  try {
    const path = join(root, "codebot-model-names-v1.json");
    let changes = 0;
    const names = new ModelNames({ path, modelsChanged: () => changes++ });
    await runCauseEffect(names.load());
    const visibility = new ModelVisibility({
      path: join(root, "codebot-model-visibility-v1.json"),
      catalog: new ModelReleaseCatalog({ XDG_CACHE_HOME: join(root, "cache") }, root),
      listModels: () => MODELS,
      listAgents: () => [],
      customEndpoints: () => [],
      modelsChanged: () => {},
      names,
    });
    await runCauseEffect(visibility.load());
    const shownList = async () => visibility.named(await runCauseEffect(visibility.picker(MODELS)));

    const before = await shownList();
    check("with no saved names the list keeps the original names", () => {
      assert.deepEqual(
        before.map(({ id, name }) => ({ id, name })),
        MODELS.map(({ id, name }) => ({ id, name })),
      );
    });

    const renamed = await runCauseEffect(
      visibility.rename(
        parseProviderModelNameChange({ provider: "claude", id: "claude-haiku-4-5", name: "  Fast  model " }),
      ),
    );
    check("rename stores a trimmed name and the settings show the original name too", () => {
      const entry = renamed.models.find((item) => item.id === "claude-haiku-4-5");
      assert.deepEqual(entry, { id: "claude-haiku-4-5", name: "Claude Haiku 4.5", customName: "Fast model" });
      assert.equal(changes, 1, "A rename tells the app that the model list changed.");
    });

    const stored = JSON.parse(await readFile(path, "utf8"));
    check("the file stores the name under the real model ID", () => {
      assert.deepEqual(stored, { version: 1, providers: { claude: { names: { "claude-haiku-4-5": "Fast model" } } } });
    });

    const reloaded = new ModelNames({ path, modelsChanged: () => {} });
    await runCauseEffect(reloaded.load());
    check("a new start reads the saved name", () => {
      assert.equal(reloaded.nameOf("claude", "claude-haiku-4-5"), "Fast model");
      assert.equal(reloaded.nameOf("claude", "claude-opus-4-5"), undefined);
    });

    await runCauseEffect(
      visibility.rename(
        parseProviderModelNameChange({ provider: "opencode", id: "opencode/big-pickle", name: "Pickle" }),
      ),
    );
    await runCauseEffect(
      visibility.rename(
        parseProviderModelNameChange({ provider: "openrouter", id: "anthropic/claude-sonnet-4.5", name: "Writer" }),
      ),
    );
    const after = await shownList();
    check("the model list shows the custom names and keeps every model ID", () => {
      assert.deepEqual(
        after.map(({ provider, id }) => ({ provider, id })),
        MODELS.map(({ provider, id }) => ({ provider, id })),
      );
      assert.deepEqual(
        after.map(({ name }) => name),
        ["Fast model", "Claude Opus 4.5", "OpenCode Zen/Pickle", "OpenCode Zen/Pickle (high)", "Anthropic: Writer"],
      );
    });

    check("a choice from the renamed list sends the real model ID", () => {
      const chosen = after.find((option) => option.name === "Fast model");
      assert.equal(chosen?.id, "claude-haiku-4-5");
      assert.equal(chosen?.provider, "claude");
    });

    check("the source model list is not changed", () => {
      assert.equal(MODELS[0]?.name, "Claude Haiku 4.5");
    });

    const emptied = await runCauseEffect(
      visibility.rename(
        parseProviderModelNameChange({ provider: "openrouter", id: "anthropic/claude-sonnet-4.5", name: "   " }),
      ),
    );
    check("an empty name resets the model to its original name", () => {
      assert.equal(emptied.models.find((item) => item.id === "anthropic/claude-sonnet-4.5")?.customName, undefined);
    });

    const reset = await runCauseEffect(
      visibility.rename(parseProviderModelNameChange({ provider: "claude", id: "claude-haiku-4-5", name: null })),
    );
    const resetList = await shownList();
    check("reset to the original name removes the name from the list", () => {
      assert.equal(reset.models.find((item) => item.id === "claude-haiku-4-5")?.customName, undefined);
      assert.equal(resetList[0]?.name, "Claude Haiku 4.5");
    });
    const afterReset = JSON.parse(await readFile(path, "utf8"));
    check("the file keeps only the names that remain", () => {
      assert.deepEqual(afterReset, {
        version: 1,
        providers: { opencode: { names: { "opencode/big-pickle": "Pickle" } } },
      });
    });

    check("a name that is too long is refused", () => {
      assert.throws(() =>
        parseProviderModelNameChange({ provider: "claude", id: "claude-haiku-4-5", name: "x".repeat(161) }),
      );
    });

    await writeFile(path, "{ not json");
    const damaged = new ModelNames({ path, modelsChanged: () => {} });
    await runCauseEffect(damaged.load());
    check("a damaged file starts with no names", () => {
      assert.equal(damaged.nameOf("opencode", "opencode/big-pickle"), undefined);
    });
  } finally {
    await rm(root, { recursive: true, force: true });
  }
  await mkdir(OUT, { recursive: true });
  await writeFile(join(OUT, "report.json"), `${JSON.stringify({ passed: true, checks }, null, 2)}\n`);
  process.stdout.write(`model-names e2e: ${checks.length} checks passed. Report: ${join(OUT, "report.json")}\n`);
}

await main();
