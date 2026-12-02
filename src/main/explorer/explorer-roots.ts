import type { AgentSummary, ExplorerScope } from "@codebot/contracts/ipc";
import { sourceText } from "@codebot/i18n/source";
import { agentWorkingDirectory, effectiveAgentFolders } from "../../backend/agent/workspace-sandbox";

export interface ExplorerAgentSource {
  listAgents(): readonly Pick<AgentSummary, "id" | "workspacePath" | "additionalFolders">[];
}

export function explorerScopeFolders(scope: ExplorerScope, agents: ExplorerAgentSource): string[] {
  const agent = agents.listAgents().find((candidate) => candidate.id === scope.agentId);
  if (!agent) throw new Error(sourceText("error.explorer.unknownAgent"));
  return [...new Set([agentWorkingDirectory(agent), ...effectiveAgentFolders(agent)])];
}
