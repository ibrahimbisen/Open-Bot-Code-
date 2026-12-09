import type { AgentModelId, AgentProviderId, AgentReasoningEffort, ProjectRuntime } from "@codebot/contracts/ipc";
import { ProviderModelPicker } from "@codebot/ui/components/ProviderModelPicker";
import { useText } from "@codebot/ui/text";
import { useAgents } from "../agents/agents-context";
import { confirmModelChange } from "../model-confirm/model-confirm-state";

export function ProjectModelPicker(props: {
  runtime: ProjectRuntime;
  label: string;
  confirmName: string;
  variant?: "pill" | "field";
  disabled?: boolean;
  onChange: (runtime: ProjectRuntime) => void;
}) {
  const { modelOptions, agentStatus } = useAgents();
  const { t } = useText();
  async function choose(
    model: AgentModelId,
    provider: AgentProviderId,
    accountId?: string | null,
    effort?: AgentReasoningEffort,
  ): Promise<void> {
    const { runtime, onChange } = props;
    const name = modelOptions().find((option) => option.provider === provider && option.id === model)?.name ?? model;
    const changed = provider !== runtime.provider || model !== runtime.model;
    if (changed && !(await confirmModelChange(props.confirmName, name))) return;
    onChange({
      provider,
      model,
      reasoningEffort: effort ?? runtime.reasoningEffort,
      ...(accountId ? { providerAccountId: accountId } : {}),
    });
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
