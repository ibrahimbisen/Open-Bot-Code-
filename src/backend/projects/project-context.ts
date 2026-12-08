import type { AgentProviderId, ProjectAccessLevel, ProjectRuntime } from "@codebot/contracts/ipc";

export interface AgentProjectContext {
  projectId: string;
  projectName: string;
  mainFolder: string;
  workspace: string;
  folders: readonly string[];
  accessLevel: ProjectAccessLevel;
  replyRule: string | null;
  instructions: string;
}

type AgentProjectContextSource = (agentId: string) => AgentProjectContext | null;

let contextOf: AgentProjectContextSource = () => null;

export function setAgentProjectContextSource(source: AgentProjectContextSource): void {
  contextOf = source;
}

export function agentProjectContext(agentId: string): AgentProjectContext | null {
  return contextOf(agentId);
}

type ChatRuntimeSource = (agentId: string, taskId: string) => ProjectRuntime | null;

let chatRuntimeOf: ChatRuntimeSource = () => null;

export function setChatRuntimeSource(source: ChatRuntimeSource): void {
  chatRuntimeOf = source;
}

export function chatRuntimeOverride(agentId: string, taskId: string): ProjectRuntime | null {
  return chatRuntimeOf(agentId, taskId);
}

export interface ProjectProviderUseSource {
  block(agentId: string, provider: AgentProviderId, accountId: string | undefined): string | null;
  forcesOn(agentId: string, provider: AgentProviderId): boolean;
  accountOn(agentId: string, provider: AgentProviderId, accountId: string): boolean;
}

const NO_PROJECT_PROVIDER_USE: ProjectProviderUseSource = {
  block: () => null,
  forcesOn: () => false,
  accountOn: () => true,
};

let providerUseOf: ProjectProviderUseSource = NO_PROJECT_PROVIDER_USE;

export function setProjectProviderUseSource(source: ProjectProviderUseSource | null): void {
  providerUseOf = source ?? NO_PROJECT_PROVIDER_USE;
}

export function projectProviderUse(): ProjectProviderUseSource {
  return providerUseOf;
}
