import { isOpusModel } from "@codebot/contracts/agent-providers";
import type { AgentModelId, AgentProviderId, AgentReasoningEffort } from "@codebot/contracts/ipc";
import { createSignal } from "solid-js";
import { confirmStateChanged, modelConfirmed, rememberModelConfirmed } from "./model-confirm-storage";

export interface ModelRuntime {
  provider: string;
  model: string;
}

export interface OpusChoice {
  provider: AgentProviderId;
  model: AgentModelId;
  name: string;
  efforts: readonly AgentReasoningEffort[];
  defaultEffort: AgentReasoningEffort;
}

export interface ModelConfirmHostApi {
  opus: (serverId: string) => OpusChoice | undefined;
  switchAgent: (serverId: string, agentId: string, opus: OpusChoice) => Promise<void>;
}

export interface ModelConfirmRequest {
  kind: "change" | "chat" | "channel" | "create";
  agentName: string;
  modelName: string;
  claude: boolean;
  opus: OpusChoice | undefined;
  useOpus: (opus: OpusChoice) => Promise<void>;
}

type ModelConfirmAnswer = "opus" | "keep" | "cancel";

interface PendingModelConfirm extends ModelConfirmRequest {
  settle: (answer: ModelConfirmAnswer) => void;
}

export interface ModelConfirmAgent extends ModelRuntime {
  id: string;
  name: string;
  modelName: string;
}

const [pendingModelConfirm, setPendingModelConfirm] = createSignal<PendingModelConfirm | null>(null);
let pending: PendingModelConfirm | null = null;
const hosts: ModelConfirmHostApi[] = [];

export { pendingModelConfirm };

export function openModelConfirm(): ModelConfirmRequest | null {
  return pending;
}

export function registerModelConfirmHost(host: ModelConfirmHostApi): () => void {
  hosts.push(host);
  confirmStateChanged();
  return () => {
    hosts.splice(hosts.indexOf(host), 1);
    if (hosts.length === 0) settleModelConfirm("cancel");
  };
}

export function settleModelConfirm(answer: ModelConfirmAnswer): void {
  const current = pending;
  if (!current) return;
  pending = null;
  setPendingModelConfirm(null);
  current.settle(answer);
}

function ask(request: ModelConfirmRequest): Promise<ModelConfirmAnswer> {
  if (hosts.length === 0) return Promise.resolve("keep");
  if (pending) return Promise.resolve("cancel");
  return new Promise((resolve) => {
    pending = { ...request, settle: resolve };
    setPendingModelConfirm(pending);
  });
}

function opusOf(serverId: string): OpusChoice | undefined {
  return hosts.at(-1)?.opus(serverId);
}

function worthAsking(serverId: string, runtime: ModelRuntime): boolean {
  if (runtime.model === "" || isOpusModel(runtime.model)) return false;
  return runtime.provider === "claude" || opusOf(serverId) !== undefined;
}

export function agentToConfirm(
  agent: { id: string; name: string; pendingRuntime?: ModelRuntime | null | undefined } & ModelRuntime,
  modelName: (runtime: ModelRuntime) => string | undefined,
): ModelConfirmAgent {
  const { provider, model } = agent.pendingRuntime ?? agent;
  return { id: agent.id, name: agent.name, provider, model, modelName: modelName({ provider, model }) ?? model };
}

export function agentsNeedConfirm(serverId: string, agents: readonly ModelConfirmAgent[]): ModelConfirmAgent[] {
  return agents.filter(
    (agent) => !modelConfirmed(serverId, agent.id, agent) && hosts.length > 0 && worthAsking(serverId, agent),
  );
}

export function shortModelName(name: string): string {
  return name.replace(/^Claude\s+(?=\S)/, "");
}

export interface ConfirmMessageOptions {
  sameProvider?: boolean;
  useOpus?: (opus: OpusChoice) => Promise<void>;
}

export async function confirmMessageModels(
  serverId: string,
  agents: readonly ModelConfirmAgent[],
  options: ConfirmMessageOptions = {},
): Promise<boolean> {
  const asked = agentsNeedConfirm(serverId, agents);
  const [first] = asked;
  if (!first) return true;
  const several = asked.length > 1;
  const opus = opusOf(serverId);
  const switchAll = async (choice: OpusChoice) => {
    const host = hosts.at(-1);
    for (const agent of asked) await host?.switchAgent(serverId, agent.id, choice);
  };
  const answer = await ask({
    kind: several ? "channel" : "chat",
    agentName: several ? asked.map((agent) => `${agent.name} (${agent.modelName})`).join(", ") : first.name,
    modelName: first.modelName,
    claude: asked.every((agent) => agent.provider === "claude"),
    opus: options.sameProvider && opus?.provider !== first.provider ? undefined : opus,
    useOpus: options.useOpus ?? switchAll,
  });
  if (answer === "keep") for (const agent of asked) rememberModelConfirmed(serverId, agent.id, agent);
  return answer !== "cancel";
}

export interface ModelChange<Runtime extends ModelRuntime> {
  kind: "change" | "create";
  serverId: string;
  agentId?: string | undefined;
  agentName: string;
  current?: ModelRuntime | undefined;
  next: Runtime;
  nextName: string | undefined;
  sameProvider?: boolean;
  withoutOpus?: boolean;
}

export async function confirmModelChoice<Runtime extends ModelRuntime>(
  change: ModelChange<Runtime>,
): Promise<{ kind: "keep"; runtime: Runtime } | { kind: "opus"; opus: OpusChoice } | null> {
  const { serverId, agentId, current, next } = change;
  const unchanged = current?.provider === next.provider && current.model === next.model;
  const known = agentId !== undefined && modelConfirmed(serverId, agentId, next);
  if (hosts.length === 0 || unchanged || known || !worthAsking(serverId, next)) return { kind: "keep", runtime: next };
  const offered = change.withoutOpus ? undefined : opusOf(serverId);
  const opus = change.sameProvider && offered?.provider !== next.provider ? undefined : offered;
  const answer = await ask({
    kind: change.kind,
    agentName: change.agentName,
    modelName: change.nextName ?? next.model,
    claude: next.provider === "claude",
    opus,
    useOpus: () => Promise.resolve(),
  });
  if (answer === "cancel") return null;
  if (answer === "opus" && opus) return { kind: "opus", opus };
  if (agentId !== undefined) rememberModelConfirmed(serverId, agentId, next);
  return { kind: "keep", runtime: next };
}

export function opusEffort(opus: OpusChoice, effort: AgentReasoningEffort | undefined): AgentReasoningEffort {
  return effort !== undefined && opus.efforts.includes(effort) ? effort : opus.defaultEffort;
}

export function withOpusRuntime<Runtime extends { reasoningEffort?: AgentReasoningEffort | undefined } & ModelRuntime>(
  runtime: Runtime,
  opus: OpusChoice,
) {
  return {
    ...runtime,
    provider: opus.provider,
    model: opus.model,
    reasoningEffort: opusEffort(opus, runtime.reasoningEffort),
  };
}
