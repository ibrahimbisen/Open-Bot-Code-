import { ProviderLogo } from "@codebot/brand";
import { ConfirmDialog, Cpu } from "@codebot/ui";
import { useText } from "@codebot/ui/text";
import { createSignal, onSettled, untrack } from "solid-js";
import {
  type ModelConfirmHostApi,
  type ModelConfirmRequest,
  pendingModelConfirm,
  registerModelConfirmHost,
  settleModelConfirm,
  shortModelName,
} from "./model-confirm-state";

export function ModelConfirmHost(props: { api: ModelConfirmHostApi }) {
  const { t, errorMessage } = useText();
  const [error, setError] = createSignal<string | null>(null);
  onSettled(() => registerModelConfirmHost(untrack(() => props.api)));
  const values = (request: ModelConfirmRequest) => ({ agent: request.agentName, model: request.modelName });
  const title = () => {
    const kind = pendingModelConfirm()?.kind;
    if (kind === "chat") return t("agent.modelConfirm.chatTitle");
    if (kind === "channel") return t("agent.modelConfirm.channelTitle");
    if (kind === "create") return t("agent.modelConfirm.createTitle");
    return t("agent.modelConfirm.changeTitle");
  };
  const description = () => {
    const request = pendingModelConfirm();
    if (!request) return "";
    if (request.kind === "chat") return t("agent.modelConfirm.chatDescription", values(request));
    if (request.kind === "channel") return request.agentName;
    if (request.kind === "create") return t("agent.modelConfirm.createDescription", values(request));
    return t("agent.modelConfirm.changeDescription", values(request));
  };
  const keepLabel = () => {
    const request = pendingModelConfirm();
    if (!request) return "";
    if (request.kind === "channel") return t("agent.modelConfirm.keepSeveral");
    const model = shortModelName(request.modelName);
    return t(request.kind === "chat" ? "agent.modelConfirm.keep" : "agent.modelConfirm.use", { model });
  };
  const opusName = () => pendingModelConfirm()?.opus?.name;
  const claudeMark = () => opusName() !== undefined || pendingModelConfirm()?.claude === true;
  const opusLabel = () => {
    const model = opusName();
    return model === undefined ? undefined : t("agent.modelConfirm.use", { model: shortModelName(model) });
  };

  function finish(answer: "opus" | "keep" | "cancel"): void {
    setError(null);
    settleModelConfirm(answer);
  }

  async function useOpus(): Promise<void> {
    const request = pendingModelConfirm();
    if (!request?.opus) return finish("keep");
    setError(null);
    try {
      await request.useOpus(request.opus);
    } catch (cause) {
      if (pendingModelConfirm() === request) setError(errorMessage(cause, t("composer.error.changeModel")));
      return;
    }
    if (pendingModelConfirm() === request) finish("opus");
  }

  return (
    <ConfirmDialog
      open={pendingModelConfirm() !== null}
      tone="default"
      dismissWhilePending
      actionsLayout="stacked"
      icon={claudeMark() ? <ProviderLogo provider="claude" /> : <Cpu />}
      initialFocus={opusName() !== undefined && pendingModelConfirm()?.claude ? "confirm" : "cancel"}
      title={title()}
      description={description()}
      error={error() ?? undefined}
      confirmLabel={opusLabel() ?? keepLabel()}
      alternativeLabel={opusName() === undefined ? undefined : keepLabel()}
      onAlternative={() => finish("keep")}
      onConfirm={useOpus}
      onCancel={() => finish("cancel")}
    />
  );
}
