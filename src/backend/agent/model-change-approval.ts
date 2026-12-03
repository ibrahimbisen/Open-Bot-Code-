import { isOpusModel, newAgentModel } from "@codebot/contracts/agent-providers";
import {
  type AgentModelChoice,
  type AgentModelOption,
  type AgentSummary,
  sameAgentModelChoice,
} from "@codebot/contracts/ipc";
import { sourceText } from "@codebot/i18n/source";
import { Effect } from "effect";
import type { DynamicToolCallParams } from "../protocol";
import { AgentSettingsRefused } from "./agent-settings-refused";
import type { ToolApprovalDecision } from "./attention-registry";
import type { CodeBotToolRouterHooks } from "./codebot-tool-router";
import {
  type ModelRequest,
  providerCanRun,
  requestedRuntime,
  requestedToolModel,
  requireReasoningEffort,
  requireRunnableChange,
  requireRunnableProvider,
} from "./model-tools";
import { createAgentToolSchema, updateAgentsToolSchema, updateProfileToolSchema } from "./profile-tools";
import { type CodeBotToolResponse, codeBotToolFailure, codeBotToolResult } from "./routine-tools";
import type { ToolOperationFailed } from "./tool-operation";

type ModelHooks = Pick<CodeBotToolRouterHooks, "listAgents" | "listModels" | "agentModels" | "providerStatuses">;

interface ModelApproval {
  senderAgentId: string;
  requestedByPerson: boolean;
  approve(reason: string): Effect.Effect<ToolApprovalDecision, ToolOperationFailed>;
}

interface AskedModel {
  provider: string;
  model: string;
  reason: string;
}

function listedOpus(hooks: Pick<ModelHooks, "listModels" | "providerStatuses">): AgentModelOption | null {
  const opus = newAgentModel("claude", hooks.listModels());
  return opus && isOpusModel(opus.id) && providerCanRun("claude", hooks.providerStatuses()) ? opus : null;
}

function belowOpus(choice: { provider: string; model: string }): boolean {
  return choice.provider === "claude" && !isOpusModel(choice.model);
}

export function creationModelRequest(
  request: ModelRequest,
  caller: AgentSummary,
  hooks: Pick<ModelHooks, "listModels" | "agentModels" | "providerStatuses">,
): { requested: AgentModelOption | null; inherited: boolean; keepsAccount: boolean } {
  const listed = hooks.listModels();
  const named = requestedToolModel(request, listed);
  if (named) {
    requireRunnableProvider(named, hooks.providerStatuses());
    return { requested: named, inherited: false, keepsAccount: false };
  }
  const opus = belowOpus(caller) ? listedOpus(hooks) : null;
  const inherited =
    opus === null
      ? (listed.find((model) => model.provider === caller.provider && model.id === caller.model) ?? null)
      : null;
  if (
    opus === null &&
    inherited === null &&
    (caller.provider === "acp" || !listed.some((model) => model.provider === caller.provider))
  ) {
    throw new AgentSettingsRefused(sourceText("error.agent.creatorModelNotListed", { model: caller.model }));
  }
  const requested = opus ?? inherited;
  if (requested && request.reasoningEffort !== undefined) requireReasoningEffort(requested, request.reasoningEffort);
  const keepsAccount =
    opus === null
      ? inherited !== null
      : hooks
          .agentModels({ provider: opus.provider, providerAccountId: caller.providerAccountId })
          .some((model) => model.provider === opus.provider && model.id === opus.id);
  return { requested, inherited: inherited !== null, keepsAccount };
}

function modelName(models: readonly AgentModelOption[], provider: string, model: string): string {
  return models.find((option) => option.provider === provider && option.id === model)?.name ?? model;
}

function askedCreation(params: DynamicToolCallParams, caller: AgentSummary, hooks: ModelHooks): AskedModel[] {
  const parsed = createAgentToolSchema.safeParse(params.arguments);
  if (!parsed.success) return [];
  const { name, provider, model, reasoningEffort } = parsed.data;
  const { requested, inherited } = creationModelRequest({ provider, model, reasoningEffort }, caller, hooks);
  if (!requested || (inherited && caller.provider !== "claude")) return [];
  return [
    {
      provider: requested.provider,
      model: requested.id,
      reason: sourceText("status.agent.createWithModel", { agent: name, model: requested.name }),
    },
  ];
}

interface RequestedChange {
  agentIds: string[];
  request: ModelRequest;
  providerAccountId?: string | null | undefined;
  backups: readonly AgentModelChoice[];
}

function requestedChange(params: DynamicToolCallParams): RequestedChange | null {
  if (params.tool === "update_profile") {
    const parsed = updateProfileToolSchema.safeParse(params.arguments);
    if (!parsed.success) return null;
    const { agentId, provider, model, reasoningEffort, providerAccountId, backupModels } = parsed.data;
    const backups = (backupModels?.order ?? []).map((choice) => ({
      provider: choice.provider,
      model: choice.model,
      ...(choice.providerAccountId ? { providerAccountId: choice.providerAccountId } : {}),
    }));
    return { agentIds: [agentId], request: { provider, model, reasoningEffort }, providerAccountId, backups };
  }
  const parsed = updateAgentsToolSchema.safeParse(params.arguments);
  if (!parsed.success) return null;
  const { agentIds, provider, model, reasoningEffort } = parsed.data;
  return { agentIds, request: { provider, model, reasoningEffort }, backups: [] };
}

function changedModel(target: AgentSummary, change: RequestedChange, hooks: ModelHooks) {
  const { request, providerAccountId } = change;
  if (request.provider === undefined && request.model === undefined) return null;
  const provider = request.provider ?? target.provider;
  const ownAccount = provider === target.provider ? target.providerAccountId : undefined;
  const models = hooks.agentModels({
    provider,
    providerAccountId: providerAccountId === undefined ? ownAccount : (providerAccountId ?? undefined),
  });
  const runtime = requestedRuntime(target, request, models);
  requireRunnableChange(target, runtime, hooks.providerStatuses());
  if (!runtime.model) return null;
  const current = target.pendingRuntime ?? target;
  const next = { provider: runtime.provider ?? target.provider, model: runtime.model };
  if (next.provider === current.provider && next.model === current.model) return null;
  return { ...next, name: modelName(models, next.provider, next.model) };
}

function askedChanges(params: DynamicToolCallParams, hooks: ModelHooks): AskedModel[] {
  const change = requestedChange(params);
  if (!change) return [];
  const agents = hooks.listAgents();
  const groups = new Map<string, { provider: string; model: string; name: string; agents: string[] }>();
  const asked: AskedModel[] = [];
  for (const agentId of change.agentIds) {
    const target = agents.find((agent) => agent.id === agentId);
    if (!target) continue;
    const next = changedModel(target, change, hooks);
    if (next) {
      const key = JSON.stringify([next.provider, next.model]);
      const group = groups.get(key);
      groups.set(key, { ...next, agents: [...(group?.agents ?? []), target.name] });
    }
    for (const choice of change.backups) {
      if (!belowOpus(choice)) continue;
      if (target.backupModels?.order.some((other) => sameAgentModelChoice(other, choice))) continue;
      const name = modelName(hooks.agentModels(choice), choice.provider, choice.model);
      asked.push({
        ...choice,
        reason: sourceText("status.agent.addBackupModel", { agent: target.name, model: name }),
      });
    }
  }
  for (const { provider, model, name, agents: names } of groups.values())
    asked.push({
      provider,
      model,
      reason: sourceText("status.agent.changeModel", { agents: names.join(", "), model: name }),
    });
  return asked;
}

export const refusedModelChoice = Effect.fn("ModelChangeApproval.refused")(function* (
  params: DynamicToolCallParams,
  hooks: ModelHooks,
  approval: ModelApproval,
): Effect.fn.Return<CodeBotToolResponse | null, ToolOperationFailed> {
  const opus = listedOpus(hooks);
  const caller = hooks.listAgents().find((agent) => agent.id === approval.senderAgentId);
  const choices = yield* Effect.sync(() => {
    try {
      if (params.tool === "create_agent") return caller ? askedCreation(params, caller, hooks) : [];
      return askedChanges(params, hooks);
    } catch {
      return [];
    }
  });
  const asked = choices.filter((choice) => belowOpus(choice) || (opus !== null && !isOpusModel(choice.model)));
  if (!approval.requestedByPerson) {
    const refused = asked.find(belowOpus);
    if (!refused) return null;
    return codeBotToolFailure(
      `Nothing was changed. ${refused.model} is below Opus, and only a person's message, in your CodeBot chat or a thread they opened, can choose it. Continue with ${opus ? opus.id : "the current model"}, or tell the user. Do not retry with this model in this turn.`,
    );
  }
  for (const choice of asked) {
    const decision = yield* approval.approve(choice.reason);
    if (decision === "accept") continue;
    return codeBotToolResult(
      decision === "cancel"
        ? { status: "cancelled", next: "Nobody answered the card, so nothing was changed." }
        : {
            status: "declined",
            next: `The user selected Deny, so nothing was changed. Do not choose this model another way, and do not ask again for this request.${opus ? ` You can use ${opus.id}.` : ""}`,
          },
    );
  }
  return null;
});
