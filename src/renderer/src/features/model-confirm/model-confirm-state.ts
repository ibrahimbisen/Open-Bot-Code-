import { isOpusModel } from "@codebot/contracts/agent-providers";
import { createSignal } from "solid-js";

export interface ModelConfirmRequest {
  kind: "change" | "chat" | "create" | "channel";
  model: string;
  agentName: string;
}

interface PendingModelConfirm extends ModelConfirmRequest {
  settle: (confirmed: boolean) => void;
}

export interface AgentModelRef {
  provider: string;
  model: string;
}

const [pendingModelConfirm, setPendingModelConfirm] = createSignal<PendingModelConfirm | null>(null);
const confirmedChats = new Set<string>();
let pending: PendingModelConfirm | null = null;
let hosts = 0;

export { pendingModelConfirm };

export function registerModelConfirmHost(): () => void {
  hosts += 1;
  return () => {
    hosts -= 1;
    if (hosts === 0) settleModelConfirm(false);
  };
}

export function settleModelConfirm(confirmed: boolean): void {
  const current = pending;
  if (!current) return;
  pending = null;
  setPendingModelConfirm(null);
  current.settle(confirmed);
}

function askModelConfirm(request: ModelConfirmRequest): Promise<boolean> {
  if (hosts === 0) return Promise.resolve(true);
  if (pending) return Promise.resolve(false);
  return new Promise((resolve) => {
    pending = { ...request, settle: resolve };
    setPendingModelConfirm(pending);
  });
}

export function confirmModelChange(agentName: string, model: string): Promise<boolean> {
  return askModelConfirm({ kind: "change", model, agentName });
}

export function confirmAgentCreation(agentName: string, model: string, modelName = model): Promise<boolean> {
  return isOpusModel(model) ? Promise.resolve(true) : askModelConfirm({ kind: "create", model: modelName, agentName });
}

function chatKey(serverId: string, agentId: string, runtime: AgentModelRef): string {
  return JSON.stringify([serverId, agentId, runtime.provider, runtime.model]);
}

export function chatNeedsModelConfirm(serverId: string, agentId: string, runtime: AgentModelRef): boolean {
  return hosts > 0 && !isOpusModel(runtime.model) && !confirmedChats.has(chatKey(serverId, agentId, runtime));
}

export async function confirmChatModel(
  serverId: string,
  agentId: string,
  agentName: string,
  runtime: AgentModelRef,
  modelName: string,
): Promise<boolean> {
  if (!chatNeedsModelConfirm(serverId, agentId, runtime)) return true;
  const confirmed = await askModelConfirm({ kind: "chat", model: modelName, agentName });
  if (confirmed) confirmedChats.add(chatKey(serverId, agentId, runtime));
  return confirmed;
}

export interface ChatModelAgent extends AgentModelRef {
  id: string;
  name: string;
  modelName: string;
}

export function chatModelAgent(
  agent: { id: string; name: string; pendingRuntime?: AgentModelRef | null | undefined } & AgentModelRef,
  modelName?: (runtime: AgentModelRef) => string | undefined,
): ChatModelAgent {
  const { provider, model } = agent.pendingRuntime ?? agent;
  return { id: agent.id, name: agent.name, provider, model, modelName: modelName?.({ provider, model }) ?? model };
}

export function chatAgentsNeedConfirm(serverId: string, agents: readonly ChatModelAgent[]): ChatModelAgent[] {
  return agents.filter((agent) => chatNeedsModelConfirm(serverId, agent.id, agent));
}

export async function confirmChatAgents(serverId: string, agents: readonly ChatModelAgent[]): Promise<boolean> {
  const asked = chatAgentsNeedConfirm(serverId, agents);
  const [first] = asked;
  if (!first) return true;
  if (asked.length === 1) return confirmChatModel(serverId, first.id, first.name, first, first.modelName);
  const confirmed = await askModelConfirm({
    kind: "channel",
    model: "",
    agentName: asked.map((agent) => `${agent.name} (${agent.modelName})`).join(", "),
  });
  if (confirmed) for (const agent of asked) confirmedChats.add(chatKey(serverId, agent.id, agent));
  return confirmed;
}
