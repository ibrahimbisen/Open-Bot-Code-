import assert from "node:assert/strict";
import { EventEmitter } from "node:events";
import { mkdirSync, writeFileSync } from "node:fs";
import { mkdtemp } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import {
  AGENT_PROVIDERS,
  type AgentModelId,
  type AgentStatus,
  type AgentSummary,
  defaultProviderModel,
} from "@codebot/contracts/ipc";
import { resolveCreationModel } from "@codebot/ui/features/agents/agent-creation-model";
import { Effect } from "effect";
import type { AgentBrowserHost } from "../src/backend/agent/turn-lifecycle";
import type { AgentClient, DiagnosticOrigin } from "../src/backend/agent-client";
import type { ClaudeCliInfo } from "../src/backend/cli";
import type { AppServerNotification, AppServerRequest, RequestId, ResponseDecoder } from "../src/backend/protocol";
import { providerSync } from "../src/backend/provider-client-effects";
import type { ReadProviderHistory } from "../src/backend/provider-history";
import { standInPath, writeStandInScript } from "./stand-in-program";
import { removeTestFolder } from "./test-folder";

const OUT = resolve(import.meta.dirname, "../.codebot-build/new-agent-model-e2e");
const root = await mkdtemp(join(tmpdir(), "codebot-new-agent-model-"));
const home = join(root, "home");
const claudeExecutable = standInPath(join(root, "claude"));
const OPUS = "claude-opus-5-5";
const OLDER_OPUS = "claude-opus-5";
const HAIKU = "claude-haiku-5-5";
const SONNET = "claude-sonnet-5-5";
const FULL_LIST: AgentModelId[] = [HAIKU, SONNET, OPUS, OLDER_OPUS];
let listed: AgentModelId[] = FULL_LIST;

process.env.HOME = home;
process.env.USERPROFILE = home;
process.env.CODEBOT_CLAUDE_PATH = claudeExecutable;
process.env.CLAUDE_CONFIG_DIR = join(home, ".claude");
mkdirSync(home, { recursive: true });

const { AgentService } = await import("../src/backend/agent-service");
const { AgentStore } = await import("../src/backend/agent-store");
const { backgroundModel } = await import("../src/backend/agent/background-model");
const { startingModel } = await import("../src/backend/agent/model-choice");
const { requestedRuntime, requestedToolModel } = await import("../src/backend/agent/model-tools");
const { ClaudeAgentClient } = await import("../src/backend/claude-client");
const { runCauseEffect } = await import("../src/backend/effect-boundary");
const { MailboxStore } = await import("../src/backend/mailbox-store");
const { CodeBotDatabase } = await import("../src/backend/codebot-database");

const STAND_IN_CLAUDE = `#!${process.execPath}
const fs = require("node:fs");
const { join } = require("node:path");
const { randomUUID } = require("node:crypto");
const args = process.argv.slice(2);
if (args.includes("--version")) {
  process.stdout.write("2.1.302 (Claude Code)\\n");
  process.exit(0);
}
process.exit(1);
`;

function modelRow(model: AgentModelId) {
  return {
    model,
    displayName: model,
    defaultReasoningEffort: "high",
    supportedReasoningEfforts: ["low", "medium", "high"].map((reasoningEffort) => ({ reasoningEffort })),
  };
}

interface ClientEvents {
  notification: [notification: AppServerNotification];
  request: [request: AppServerRequest];
  exit: [error: Error];
  diagnostic: [message: string, origin?: DiagnosticOrigin];
}

class ClaudeStandIn extends EventEmitter<ClientEvents> implements AgentClient {
  readonly provider = "claude";
  readonly contextCompaction = "native";
  readonly #real: InstanceType<typeof ClaudeAgentClient>;
  readonly readHistory: ReadProviderHistory;

  constructor(cli: ClaudeCliInfo) {
    super();
    this.#real = new ClaudeAgentClient(cli);
    this.readHistory = this.#real.readHistory;
    this.#real.on("notification", (notification) => this.emit("notification", notification));
    this.#real.on("request", (request) => this.emit("request", request));
    this.#real.on("diagnostic", (message) => this.emit("diagnostic", message));
    this.#real.on("exit", (error) => this.emit("exit", error));
  }

  get running(): boolean {
    return this.#real.running;
  }

  start(): void {
    this.#real.start();
  }

  stop() {
    return this.#real.stop();
  }

  canReleaseProcess = () => this.#real.canReleaseProcess();

  releaseThread(externalThreadId: string) {
    return this.#real.releaseThread(externalThreadId);
  }

  releaseIdleThreads() {
    return this.#real.releaseIdleThreads();
  }

  request<T>(method: string, params: unknown, decoder: ResponseDecoder<T>, timeoutMs?: number) {
    if (!this.#real.running) return this.#real.request(method, params, decoder, timeoutMs);
    switch (method) {
      case "account/read":
        return providerSync(() => decoder({ account: { type: "claude", email: "claude@example.com" } }));
      case "account/rateLimits/read":
        return providerSync(() => decoder({ rateLimits: null, rateLimitsByLimitId: null }));
      case "model/list":
        return providerSync(() => decoder({ data: listed.map(modelRow) }));
      default:
        return this.#real.request(method, params, decoder, timeoutMs);
    }
  }

  notify(): void {
    this.#real.notify();
  }

  respond(id: RequestId, result: unknown): void {
    this.#real.respond(id, result);
  }

  respondError(id: RequestId, error: Parameters<AgentClient["respondError"]>[1]): void {
    this.#real.respondError(id, error);
  }
}

const unused = () => Effect.die(new Error("Not used by this check."));
const browser: AgentBrowserHost = {
  listTabs: () => [],
  toolCanUseTab: () => false,
  beginTakeover: unused,
  endTakeover: () => {},
  userControlTabFor: () => null,
  awaitUserControlRelease: unused,
  resolveUploadTarget: unused,
  handleDynamicTool: unused,
  onChanged: () => () => {},
  onControlChanged: () => () => {},
  onDocumentChanged: () => () => {},
  clearControls: () => {},
  endControl: () => {},
  close: () => Effect.void,
  clearAgentSession: () => Effect.void,
  shareTab: () => undefined,
  unshareThread: () => undefined,
  agentTab: () => null,
};

function startService(
  profile: string,
  options: { preferredModel?: AgentModelId; hidden?: readonly AgentModelId[]; list?: AgentModelId[] } = {},
) {
  listed = options.list ?? FULL_LIST;
  const userData = join(root, profile);
  const database = new CodeBotDatabase(userData);
  const store = new AgentStore(userData, home, database);
  const agents = new AgentService({
    store,
    mailbox: new MailboxStore(userData, store.sharedRoot, store.database),
    browser,
    preferredProvider: "claude",
    preferredModel: options.preferredModel ?? null,
    offProviders: AGENT_PROVIDERS.filter((provider) => provider !== "claude"),
    hiddenModels: (provider) => (provider === "claude" ? new Set(options.hidden) : undefined),
    clientFactory: (_provider, cli) => new ClaudeStandIn(cli),
  });
  const claudeModels = () => agents.listModels().filter((model) => model.provider === "claude");
  const create = (input: { provider?: "claude"; model?: AgentModelId } = {}) =>
    runCauseEffect(
      agents.createAgentProfile({
        name: "New agent",
        description: "",
        avatarSeed: "new-agent",
        avatarHue: null,
        ...input,
      }),
    );
  const stop = async () => {
    await runCauseEffect(agents.stop()).catch(() => {});
    database.close();
  };
  return { agents, store, claudeModels, create, stop };
}

const report: { passed: boolean; checks: { name: string; actual: string }[]; error?: string } = {
  passed: false,
  checks: [],
};
function check<Value>(name: string, actual: Value, expected: Value): void {
  report.checks.push({ name, actual: JSON.stringify(actual) ?? "none" });
  assert.deepEqual(actual, expected, name);
}
const choice = (agent: AgentSummary) => [agent.model, agent.reasoningEffort];

await writeStandInScript(claudeExecutable, STAND_IN_CLAUDE);
let service: ReturnType<typeof startService> | null = null;
try {
  service = startService("main");
  await runCauseEffect(service.agents.initialize());
  const models = service.claudeModels();
  check(
    "Opus 5.5 is first and the other models keep their order",
    models.map((model) => model.id),
    [OPUS, HAIKU, SONNET, OLDER_OPUS],
  );
  check("an agent with no named model", choice(await service.create()), [OPUS, "high"]);
  check("an agent with only a provider", choice(await service.create({ provider: "claude" })), [OPUS, "high"]);
  const haiku = await service.create({ provider: "claude", model: HAIKU });
  check("an agent with a named model", choice(haiku), [HAIKU, "high"]);
  check(
    "a project agent",
    choice(
      await runCauseEffect(
        service.agents.createProjectAgent({
          name: "Project agent",
          avatarSeed: "project-agent",
          projectId: "project",
          role: "Engineer",
        }),
      ),
    ),
    [OPUS, "high"],
  );
  check("the create_agent tool with only a provider", requestedToolModel({ provider: "claude" }, models)?.id, OPUS);
  check(
    "an effort change of a Haiku agent",
    requestedRuntime(haiku, { provider: "claude", reasoningEffort: "low" }, models),
    { provider: "claude", model: HAIKU, reasoningEffort: "low" },
  );
  check("the background work of an Opus agent", backgroundModel({ ...haiku, model: OPUS }, models)?.id, HAIKU);
  check(
    "a generated profile and a workflow step with no model",
    startingModel("claude", models, { provider: "claude", model: null })?.id,
    HAIKU,
  );
  check("the background default of Claude", defaultProviderModel("claude"), HAIKU);

  const status: AgentStatus = service.agents.getStatus();
  const form = (preferredModel: AgentModelId | null, options = models, preferredProvider: "claude" | null = "claude") =>
    resolveCreationModel({ preferredProvider, preferredModel }, options, status)?.model;
  check("the form with no saved model", form(null), OPUS);
  check("the form with no saved provider", form(null, models, null), OPUS);
  check("the form with a saved Haiku", form(HAIKU), HAIKU);
  check("the form with a saved model that is gone", form("claude-sonnet-4"), OPUS);
  check(
    "the form on a server that lists Haiku first",
    form(
      null,
      models.toSorted((left, right) => Number(right.id === HAIKU) - Number(left.id === HAIKU)),
    ),
    OPUS,
  );
  check(
    "the form with the long context Opus only",
    form(
      null,
      models.map((model) => (model.id === OPUS ? { ...model, id: `${OPUS}[1m]` } : model)),
    ),
    `${OPUS}[1m]`,
  );
  const withoutOpus = models.filter((model) => !model.id.startsWith("claude-opus-"));
  check("the form with no Opus", form(null, withoutOpus), HAIKU);
  check(
    "the form with Opus 5.5 turned off",
    form(
      null,
      models.map((model) => (model.id === OPUS ? { ...model, listing: "kept" as const } : model)),
    ),
    OLDER_OPUS,
  );
  check(
    "the form with no Opus and no Haiku",
    form(
      null,
      withoutOpus.filter((model) => model.id !== HAIKU),
    ),
    SONNET,
  );
  await service.stop();

  service = startService("main");
  await runCauseEffect(service.agents.initialize());
  check("a saved Haiku agent after a restart", service.store.get(haiku.id)?.model, HAIKU);
  await service.stop();

  service = startService("saved", { preferredModel: HAIKU });
  await runCauseEffect(service.agents.initialize());
  check("a new agent with a saved Haiku", (await service.create()).model, HAIKU);
  await service.stop();

  service = startService("hidden", { hidden: [OPUS, OLDER_OPUS] });
  await runCauseEffect(service.agents.initialize());
  check("a new agent with Opus turned off", (await service.create()).model, HAIKU);
  await service.stop();

  service = startService("no-opus", { list: [SONNET, HAIKU] });
  await runCauseEffect(service.agents.initialize());
  check(
    "the list with no Opus keeps its order",
    service.claudeModels().map((model) => model.id),
    [SONNET, HAIKU],
  );
  check("a new agent with no Opus", (await service.create({ provider: "claude" })).model, HAIKU);
  report.passed = true;
} catch (error) {
  report.error = error instanceof Error ? (error.stack ?? error.message) : String(error);
  process.exitCode = 1;
} finally {
  await service?.stop();
  mkdirSync(OUT, { recursive: true });
  writeFileSync(join(OUT, "report.json"), `${JSON.stringify(report, null, 2)}\n`);
  await removeTestFolder(root);
  process.stdout.write(`${report.passed ? "PASS" : "FAIL"} ${join(OUT, "report.json")}\n`);
  if (report.error) process.stdout.write(`${report.error}\n`);
}
