import assert from "node:assert/strict";
import { mkdirSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { isOpusModel } from "@codebot/contracts/agent-providers";
import type { AgentModelChoice, AgentModelOption, AgentStatus, AgentSummary } from "@codebot/contracts/ipc";
import { Effect } from "effect";
import { creationModelRequest, refusedModelChoice } from "../src/backend/agent/model-change-approval";

const OUT = resolve(import.meta.dirname, "../.codebot-build/model-confirm-e2e");
const OPUS = "claude-opus-5-5";
const HAIKU = "claude-haiku-5-5";
const SONNET = "claude-sonnet-5-5";
const CODEX = "gpt-6-luna";
const SERVER = "local";
const OTHER_COMPANIES = [
  ["codex", CODEX],
  ["claude", "my-endpoint/glm-5"],
  ["claude", "claude-proxy/z-ai/glm-5"],
  ["opencode", "opencode/big-pickle"],
  ["antigravity", "gemini-4-argon"],
] as const;

interface ToolArguments {
  name?: string;
  description?: string;
  initialMessage?: string;
  agentId?: string;
  agentIds?: string[];
  provider?: string;
  model?: string;
  reasoningEffort?: string;
  backupModels?: { automatic: boolean; order: { provider: string; model: string }[] };
}

const stored = new Map<string, string>();
Object.assign(globalThis, {
  window: {
    localStorage: {
      getItem: (key: string) => stored.get(key) ?? null,
      setItem: (key: string, value: string) => stored.set(key, value),
    },
  },
});

const state = await import("../src/renderer/src/features/model-confirm/model-confirm-state");
const { opusAgentUpdate, opusModelChoice } = await import(
  "../src/renderer/src/features/model-confirm/opus-model-choice"
);

const report: { passed: boolean; checks: { name: string; actual: string }[]; error?: string } = {
  passed: false,
  checks: [],
};
function check<Value>(name: string, actual: Value, expected: Value): void {
  report.checks.push({ name, actual: JSON.stringify(actual) ?? "none" });
  assert.deepEqual(actual, expected, name);
}

function option(provider: "claude" | "codex", id: string): AgentModelOption {
  return {
    provider,
    id,
    name: `Name of ${id}`,
    description: "",
    defaultReasoningEffort: "high",
    supportedReasoningEfforts: ["low", "high"],
  };
}

const MODELS = [option("claude", OPUS), option("claude", HAIKU), option("claude", SONNET), option("codex", CODEX)];
const WITHOUT_OPUS = MODELS.filter((model) => !isOpusModel(model.id));

function agent(id: string, provider: "claude" | "codex", model: string): AgentSummary {
  return {
    id,
    name: `Agent ${id}`,
    title: "",
    description: "",
    avatarSeed: id,
    avatarHue: null,
    provider,
    model,
    reasoningEffort: "low",
    threadId: null,
    workspacePath: "/tmp",
    updatedAt: "2026-12-03T00:00:00.000Z",
    preview: "",
    avatarUrl: null,
    notifications: true,
  };
}

const STATUS: AgentStatus = {
  phase: "ready",
  cliVersion: null,
  auth: { kind: "chatgpt", email: null },
  providers: [],
  capabilities: { chat: "ready", browser: "ready", computerUse: "ready" },
  message: null,
  fullAccess: true,
};
const CODEX_AGENT = agent("codex", "codex", CODEX);
const AGENTS = [agent("opus", "claude", OPUS), agent("haiku", "claude", HAIKU), CODEX_AGENT];
const toConfirm = (id: string) => {
  const found = AGENTS.find((candidate) => candidate.id === id);
  assert.ok(found);
  return state.agentToConfirm(found, ({ model }) => `Name of ${model}`);
};

async function answer<Result>(asked: Promise<Result>, reply: "opus" | "keep" | "cancel"): Promise<Result> {
  await Promise.resolve();
  const request = state.openModelConfirm();
  assert.ok(request, "a question is open");
  if (reply === "opus" && request.opus) await request.useOpus(request.opus);
  state.settleModelConfirm(reply);
  return asked;
}

const noQuestion = (name: string, actual: unknown, expected: unknown) => {
  check(name, actual, expected);
  check(`${name}: no question`, state.openModelConfirm(), null);
};

async function checkRenderer(): Promise<void> {
  let models = MODELS;
  const switched: string[] = [];
  noQuestion(
    "a surface without a host sends the message",
    await state.confirmMessageModels(SERVER, [toConfirm("haiku")]),
    true,
  );
  const removeHost = state.registerModelConfirmHost({
    opus: () => opusModelChoice(models, STATUS),
    switchAgent: async (_serverId, agentId, opus) => {
      switched.push(`${agentId}:${opus.model}`);
    },
  });
  noQuestion("an Opus agent", await state.confirmMessageModels(SERVER, [toConfirm("opus")]), true);
  check("a cancelled message", await answer(state.confirmMessageModels(SERVER, [toConfirm("haiku")]), "cancel"), false);
  const asked = state.confirmMessageModels(SERVER, [toConfirm("haiku")]);
  check("the question names the model", state.openModelConfirm()?.modelName, `Name of ${HAIKU}`);
  check("the question offers Opus", state.openModelConfirm()?.opus?.model, OPUS);
  check("a second send during a question", await state.confirmMessageModels(SERVER, [toConfirm("haiku")]), false);
  check("Opus for a message", await answer(asked, "opus"), true);
  check("the agent moved to Opus", switched, [`haiku:${OPUS}`]);
  check(
    "a message to several agents asks once",
    await answer(
      state.confirmMessageModels(
        SERVER,
        AGENTS.map((entry) => toConfirm(entry.id)),
      ),
      "keep",
    ),
    true,
  );
  noQuestion("a remembered Haiku", await state.confirmMessageModels(SERVER, [toConfirm("haiku")]), true);
  for (const [provider, model] of OTHER_COMPANIES) {
    const other = { id: `other-${model}`, name: "Other", modelName: model, provider, model };
    noQuestion(`a message to ${model}`, await state.confirmMessageModels(SERVER, [other]), true);
    noQuestion(
      `a change to ${model}`,
      (
        await state.confirmModelChoice({
          kind: "change",
          serverId: SERVER,
          agentName: "Other",
          current: AGENTS[0],
          next: { provider, model },
          nextName: undefined,
        })
      )?.kind,
      "keep",
    );
  }
  for (const model of ["my-endpoint/anthropic/claude-sonnet-5", "claude-fable-5", "haiku"])
    check(
      `a message to ${model} is asked`,
      await answer(
        state.confirmMessageModels(SERVER, [
          { id: `asked-${model}`, name: "Asked", modelName: model, provider: "claude", model },
        ]),
        "cancel",
      ),
      false,
    );
  check(
    "a message to several agents names only Claude agents",
    await (async () => {
      const several = state.confirmMessageModels("server-5", [toConfirm("codex"), toConfirm("haiku")]);
      const name = state.openModelConfirm()?.agentName;
      await answer(several, "cancel");
      return name;
    })(),
    "Agent haiku",
  );
  check(
    "another server asks again",
    await answer(state.confirmMessageModels("server-2", [toConfirm("haiku")]), "cancel"),
    false,
  );
  const change = (next: { provider: string; model: string }, agentId = "opus") =>
    state.confirmModelChoice({
      kind: "change",
      serverId: SERVER,
      agentId,
      agentName: "Agent",
      current: AGENTS[0],
      next,
      nextName: undefined,
    });
  noQuestion("the same model", (await change({ provider: "claude", model: OPUS }))?.kind, "keep");
  noQuestion("a move to Opus", (await change({ provider: "claude", model: "claude-opus-5" }))?.kind, "keep");
  check("a cancelled change", await answer(change({ provider: "claude", model: HAIKU }), "cancel"), null);
  check(
    "Opus instead of the change",
    (await answer(change({ provider: "claude", model: HAIKU }), "opus"))?.kind,
    "opus",
  );
  check("the change anyway", (await answer(change({ provider: "claude", model: HAIKU }), "keep"))?.kind, "keep");
  noQuestion("the same change again", (await change({ provider: "claude", model: HAIKU }))?.kind, "keep");
  models = WITHOUT_OPUS;
  noQuestion("another company with no Opus", await state.confirmMessageModels("server-3", [toConfirm("codex")]), true);
  const limited = state.confirmMessageModels("server-3", [toConfirm("haiku")]);
  check("Haiku with no Opus offers no Opus", state.openModelConfirm()?.opus, undefined);
  check("Haiku with no Opus is asked", await answer(limited, "keep"), true);
  const choice = opusModelChoice(MODELS, STATUS);
  assert.ok(choice);
  check("the switch keeps the effort and clears another account", opusAgentUpdate(CODEX_AGENT, choice), {
    provider: "claude",
    model: OPUS,
    reasoningEffort: "low",
    providerAccountId: null,
  });
  const open = state.confirmMessageModels("server-4", [toConfirm("haiku")]);
  removeHost();
  check("a closed host cancels the question", await open, false);
}

async function checkBackend(): Promise<void> {
  let models = MODELS;
  const hooks = {
    listAgents: () => AGENTS,
    listModels: () => models,
    agentModels: ({ provider }: Pick<AgentModelChoice, "provider">) =>
      models.filter((model) => model.provider === provider),
    providerStatuses: () => [],
  };
  const run = async (
    tool: string,
    args: ToolArguments,
    options: { sender?: string; person?: boolean; decision?: "accept" | "decline" | "cancel" } = {},
  ) => {
    const reasons: string[] = [];
    const result = await Effect.runPromise(
      refusedModelChoice(
        { threadId: "thread", turnId: "turn", callId: "call", namespace: null, tool, arguments: args },
        hooks,
        {
          senderAgentId: options.sender ?? "opus",
          requestedByPerson: options.person ?? true,
          approve: (reason) =>
            Effect.sync(() => {
              reasons.push(reason);
              return options.decision ?? "accept";
            }),
        },
      ),
    );
    return { cards: reasons.length, text: reasons.join(" "), refused: result !== null, success: result?.success };
  };
  const update = (model: string, provider = "claude") => ({ agentIds: ["opus"], provider, model });
  const create = (extra: ToolArguments): ToolArguments => ({
    name: "New",
    description: "",
    initialMessage: "Hello",
    ...extra,
  });
  const cards = async (...input: Parameters<typeof run>) => {
    const { cards: count, refused } = await run(...input);
    return { cards: count, refused };
  };
  check("a person asks for Haiku and accepts", await cards("update_agents", update(HAIKU)), {
    cards: 1,
    refused: false,
  });
  check(
    "the card names the agent and the model",
    (await run("update_agents", update(HAIKU))).text,
    `Change the model of Agent opus to Name of ${HAIKU}.`,
  );
  for (const decision of ["decline", "cancel"] as const)
    check(`a person asks for Haiku: ${decision}`, await cards("update_agents", update(HAIKU), { decision }), {
      cards: 1,
      refused: true,
    });
  check("an unattended change to Haiku", await cards("update_agents", update(HAIKU), { person: false }), {
    cards: 0,
    refused: true,
  });
  check(
    "an unattended change to another company's model",
    await cards("update_agents", update(CODEX, "codex"), { person: false }),
    {
      cards: 0,
      refused: false,
    },
  );
  check("a person's change to another company's model", await cards("update_agents", update(CODEX, "codex")), {
    cards: 0,
    refused: false,
  });
  check(
    "create_agent with another company's model",
    await cards("create_agent", create({ provider: "codex", model: CODEX })),
    { cards: 0, refused: false },
  );
  check("a move to Opus", await cards("update_agents", { agentIds: ["haiku"], provider: "claude", model: OPUS }), {
    cards: 0,
    refused: false,
  });
  check(
    "an effort change of a Haiku agent",
    await cards("update_agents", { agentIds: ["haiku"], reasoningEffort: "high" }),
    {
      cards: 0,
      refused: false,
    },
  );
  check(
    "an unattended call that keeps a Haiku agent on Haiku",
    await cards(
      "update_agents",
      { agentIds: ["haiku"], provider: "claude", model: HAIKU },
      { sender: "haiku", person: false },
    ),
    { cards: 0, refused: false },
  );
  check(
    "update_profile to Haiku",
    await cards("update_profile", { agentId: "opus", model: HAIKU }, { person: false }),
    {
      cards: 0,
      refused: true,
    },
  );
  const backup = { agentId: "opus", backupModels: { automatic: true, order: [{ provider: "claude", model: HAIKU }] } };
  check("a Haiku backup model", await cards("update_profile", backup), { cards: 1, refused: false });
  check("an unattended Haiku backup model", await cards("update_profile", backup, { person: false }), {
    cards: 0,
    refused: true,
  });
  check("create_agent with Haiku", await cards("create_agent", create({ provider: "claude", model: HAIKU })), {
    cards: 1,
    refused: false,
  });
  check(
    "an unattended create_agent with Haiku",
    await cards("create_agent", create({ provider: "claude", model: HAIKU }), { person: false }),
    { cards: 0, refused: true },
  );
  check(
    "an unattended create_agent by a Haiku agent",
    await cards("create_agent", create({}), { sender: "haiku", person: false }),
    { cards: 0, refused: false },
  );
  check("create_agent by a Codex agent", await cards("create_agent", create({}), { sender: "codex" }), {
    cards: 0,
    refused: false,
  });
  const created = (id: string) => {
    const caller = AGENTS.find((entry) => entry.id === id);
    assert.ok(caller);
    return creationModelRequest({}, caller, hooks).requested?.id;
  };
  check("a Haiku agent creates an Opus agent", created("haiku"), OPUS);
  check("an Opus agent creates an Opus agent", created("opus"), OPUS);
  check("a Codex agent keeps its model", created("codex"), CODEX);
  models = WITHOUT_OPUS;
  check("with no Opus, an attended Haiku creation asks", await cards("create_agent", create({}), { sender: "haiku" }), {
    cards: 1,
    refused: false,
  });
  check(
    "with no Opus, an unattended creation that keeps the caller's Haiku is not refused",
    await cards("create_agent", create({}), { sender: "haiku", person: false }),
    { cards: 0, refused: false },
  );
  check(
    "with no Opus, an unattended creation that names Haiku is refused",
    await cards("create_agent", create({ provider: "claude", model: HAIKU }), { sender: "opus", person: false }),
    { cards: 0, refused: true },
  );
}

try {
  await checkRenderer();
  await checkBackend();
  report.passed = true;
} catch (error) {
  report.error = error instanceof Error ? (error.stack ?? error.message) : String(error);
  process.exitCode = 1;
} finally {
  mkdirSync(OUT, { recursive: true });
  writeFileSync(join(OUT, "report.json"), `${JSON.stringify(report, null, 2)}\n`);
  process.stdout.write(`${report.passed ? "PASS" : "FAIL"} ${join(OUT, "report.json")}\n`);
  if (report.error) process.stdout.write(`${report.error}\n`);
}
