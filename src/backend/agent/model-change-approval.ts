import type { AgentSummary } from "@codebot/contracts/ipc";
import { sourceText } from "@codebot/i18n/source";
import { Effect } from "effect";
import type { DynamicToolCallParams } from "../protocol";
import type { ToolApprovalDecision } from "./attention-registry";
import type { CodeBotToolRouterHooks } from "./codebot-tool-router";
import { type ModelRequest, requestedRuntime, requireRunnableChange } from "./model-tools";
import { updateAgentsToolSchema, updateProfileToolSchema } from "./profile-tools";
import { type CodeBotToolResponse, codeBotToolResult } from "./routine-tools";
import type { ToolOperationFailed } from "./tool-operation";

type ModelChangeHooks = Pick<CodeBotToolRouterHooks, "listAgents" | "agentModels" | "providerStatuses">;

interface RequestedChange {
  agentIds: string[];
  request: ModelRequest;
  providerAccountId?: string | null | undefined;
}

function requestedChange(params: DynamicToolCallParams): RequestedChange | null {
  if (params.tool === "update_profile") {
    const parsed = updateProfileToolSchema.safeParse(params.arguments);
    if (!parsed.success) return null;
    const { agentId, provider, model, reasoningEffort, providerAccountId } = parsed.data;
    return { agentIds: [agentId], request: { provider, model, reasoningEffort }, providerAccountId };
  }
  const parsed = updateAgentsToolSchema.safeParse(params.arguments);
  if (!parsed.success) return null;
  const { agentIds, provider, model, reasoningEffort } = parsed.data;
  return { agentIds, request: { provider, model, reasoningEffort } };
}

function changedModel(target: AgentSummary, change: RequestedChange, hooks: ModelChangeHooks): string | null {
  const provider = change.request.provider ?? target.provider;
  const ownAccount = provider === target.provider ? target.providerAccountId : undefined;
  const models = hooks.agentModels({
    provider,
    providerAccountId: change.providerAccountId === undefined ? ownAccount : (change.providerAccountId ?? undefined),
  });
  try {
    const runtime = requestedRuntime(target, change.request, models);
    requireRunnableChange(target, runtime, hooks.providerStatuses());
    if (!runtime.model) return null;
    const current = target.pendingRuntime ?? target;
    const nextProvider = runtime.provider ?? target.provider;
    if (nextProvider === current.provider && runtime.model === current.model) return null;
    return (
      models.find((option) => option.provider === nextProvider && option.id === runtime.model)?.name ?? runtime.model
    );
  } catch {
    return null;
  }
}

export const refusedModelChange = Effect.fn("ModelChangeApproval.refused")(function* (
  params: DynamicToolCallParams,
  hooks: ModelChangeHooks,
  approve: (reason: string) => Effect.Effect<ToolApprovalDecision, ToolOperationFailed>,
): Effect.fn.Return<CodeBotToolResponse | null, ToolOperationFailed> {
  const change = requestedChange(params);
  if (!change || (change.request.provider === undefined && change.request.model === undefined)) return null;
  const agents = hooks.listAgents();
  const names = new Map<string, string[]>();
  for (const agentId of change.agentIds) {
    const target = agents.find((agent) => agent.id === agentId);
    const model = target ? changedModel(target, change, hooks) : null;
    if (target && model !== null) names.set(model, [...(names.get(model) ?? []), target.name]);
  }
  for (const [model, changed] of names) {
    const decision = yield* approve(sourceText("status.agent.changeModel", { agents: changed.join(", "), model }));
    if (decision === "accept") continue;
    return codeBotToolResult(
      decision === "cancel"
        ? { status: "cancelled", next: "Nobody answered the card, so nothing was changed." }
        : {
            status: "declined",
            next: "The user selected Deny, so nothing was changed. Do not change the model another way, and do not ask again for this request.",
          },
    );
  }
  return null;
});
