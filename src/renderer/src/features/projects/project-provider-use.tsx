import { agentProviderName } from "@codebot/contracts/agent-providers";
import {
  type AgentStatus,
  type ProjectProviderUse,
  type ProjectRuntime,
  type ProjectSummary,
  projectAccountOn,
  projectProviderOn,
} from "@codebot/contracts/ipc";
import { Alert, AlertContent, AlertDescription, AlertIcon, TriangleAlert } from "@codebot/ui";
import { useText } from "@codebot/ui/text";
import { Show } from "solid-js";
import { useAgents } from "../agents/agents-context";

export function projectAgentStatus(status: AgentStatus, use: ProjectProviderUse | undefined): AgentStatus {
  if (!use || !status.providers) return status;
  return {
    ...status,
    providers: status.providers.map((row) => {
      if (row.id === "acp") return row;
      const { off: _globalOff, ...rest } = row;
      const on = projectProviderOn(use, row.id, row.off !== true);
      const accounts = row.accounts?.filter((account) => projectAccountOn(use, row.id, account.id));
      return { ...rest, ...(on ? {} : { off: true as const }), ...(accounts ? { accounts } : {}) };
    }),
  };
}

export type ProjectRuntimeBlock = "provider" | "account";

export function projectRuntimeBlock(
  status: AgentStatus,
  project: Pick<ProjectSummary, "providerUse">,
  runtime: Pick<ProjectRuntime, "provider" | "providerAccountId">,
): ProjectRuntimeBlock | null {
  const use = project.providerUse;
  if (!use || runtime.provider === "acp") return null;
  const globallyOn = !(status.providers ?? []).some((row) => row.id === runtime.provider && row.off === true);
  if (!projectProviderOn(use, runtime.provider, globallyOn)) return "provider";
  return projectAccountOn(use, runtime.provider, runtime.providerAccountId) ? null : "account";
}

export function ProjectRuntimeNotice(props: { project: ProjectSummary; runtime: ProjectRuntime }) {
  const { t } = useText();
  const agents = useAgents();
  const block = () => projectRuntimeBlock(agents.agentStatus(), props.project, props.runtime);
  return (
    <Show when={block()}>
      {(kind) => (
        <Alert tone="warning" role="status" report={false} class="project-runtime-notice">
          <AlertIcon>
            <TriangleAlert />
          </AlertIcon>
          <AlertContent>
            <AlertDescription>
              {t(kind() === "provider" ? "project.providers.blockedProvider" : "project.providers.blockedAccount", {
                provider: agentProviderName(props.runtime.provider),
              })}
            </AlertDescription>
          </AlertContent>
        </Alert>
      )}
    </Show>
  );
}
