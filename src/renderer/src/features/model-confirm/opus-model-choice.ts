import { isKnownAgentProvider, isOpusModel, leadingModel } from "@codebot/contracts/agent-providers";
import type {
  AgentReasoningEffort,
  AgentStatus,
  ClientAgentModelOption,
  UpdateAgentInput,
} from "@codebot/contracts/ipc";
import { type ModelRuntime, type OpusChoice, opusEffort } from "./model-confirm-state";

const RUNNABLE_STATES: ReadonlySet<string> = new Set(["available", "checking", "not-started"]);

export function opusModelChoice(
  models: readonly ClientAgentModelOption[],
  status: AgentStatus,
): OpusChoice | undefined {
  const listed = models.filter((option) => option.provider === "claude" && option.listing !== "kept");
  const option = leadingModel("claude", listed);
  const provider = status.providers?.find((candidate) => candidate.id === "claude");
  if (!option || !isOpusModel(option.id) || !isKnownAgentProvider(option.provider)) return undefined;
  if (provider && (provider.off || !RUNNABLE_STATES.has(provider.state))) return undefined;
  return {
    provider: option.provider,
    model: option.id,
    name: option.name,
    efforts: option.supportedReasoningEfforts,
    defaultEffort: option.defaultReasoningEffort,
  };
}

export function opusAgentUpdate(
  agent: ModelRuntime & { reasoningEffort: AgentReasoningEffort; pendingRuntime?: ModelRuntime | null | undefined },
  opus: OpusChoice,
): Omit<UpdateAgentInput, "agentId"> {
  return {
    provider: opus.provider,
    model: opus.model,
    reasoningEffort: opusEffort(opus, agent.reasoningEffort),
    ...((agent.pendingRuntime ?? agent).provider === opus.provider ? {} : { providerAccountId: null }),
  };
}
