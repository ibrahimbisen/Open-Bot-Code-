import type { AgentModelId, AgentProviderId, AgentReasoningEffort, ProjectRuntime } from "@codebot/contracts/ipc";
import { ProviderModelPicker } from "@codebot/ui/components/ProviderModelPicker";
import { findModelOption } from "@codebot/ui/components/provider-accounts";
import { useText } from "@codebot/ui/text";
import { useAgents } from "../agents/agents-context";
import { confirmModelChoice, withOpusRuntime } from "../model-confirm/model-confirm-state";
import { useServers } from "../servers/servers-context";
import { projectAgentStatus } from "./project-provider-use";
import { useProjects } from "./projects-context";

export function ProjectModelPicker(props: {
  projectId?: string;
  runtime: ProjectRuntime;
  label: string;
  confirmName: string;
  variant?: "pill" | "field";
  disabled?: boolean;
  onChange: (runtime: ProjectRuntime) => void;
}) {
  const { modelOptions, agentStatus: appStatus } = useAgents();
  const { activeServerId } = useServers();
  const { t } = useText();
  const projects = useProjects();
  const agentStatus = () =>
    projectAgentStatus(appStatus(), props.projectId ? projects.project(props.projectId)?.providerUse : undefined);

  async function choose(
    model: AgentModelId,
    provider: AgentProviderId,
    accountId?: string | null,
    effort?: AgentReasoningEffort,
  ): Promise<void> {
    const { runtime, onChange } = props;
    const next: ProjectRuntime = {
      provider,
      model,
      reasoningEffort: effort ?? runtime.reasoningEffort,
      ...(accountId ? { providerAccountId: accountId } : {}),
    };
    const choice = await confirmModelChoice({
      kind: "change",
      serverId: activeServerId(),
      agentName: props.confirmName,
      current: runtime,
      next,
      nextName: findModelOption(modelOptions(), agentStatus().providers, provider, model)?.name,
    });
    if (!choice) return;
    if (choice.kind === "keep") return onChange(next);
    const { providerAccountId, ...opus } = withOpusRuntime(next, choice.opus);
    onChange({ ...opus, ...(providerAccountId && opus.provider === provider ? { providerAccountId } : {}) });
  }

  return (
    <ProviderModelPicker
      variant={props.variant ?? "pill"}
      ariaLabel={props.label}
      provider={props.runtime.provider}
      value={props.runtime.model}
      modelOptions={modelOptions()}
      agentStatus={agentStatus()}
      providerAccountId={props.runtime.providerAccountId}
      reasoningEffort={props.runtime.reasoningEffort}
      disabled={props.disabled}
      disabledReason={t("panel.header.modelLocked")}
      onReasoningEffortChange={(effort) => props.onChange({ ...props.runtime, reasoningEffort: effort })}
      onChange={(model, provider, accountId, effort) => void choose(model, provider, accountId, effort)}
    />
  );
}
