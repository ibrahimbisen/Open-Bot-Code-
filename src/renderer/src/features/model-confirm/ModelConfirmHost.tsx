import { ConfirmDialog } from "@codebot/ui";
import { useText } from "@codebot/ui/text";
import { onSettled } from "solid-js";
import { pendingModelConfirm, registerModelConfirmHost, settleModelConfirm } from "./model-confirm-state";

export function ModelConfirmHost() {
  const { t } = useText();
  onSettled(() => registerModelConfirmHost());
  const values = () => ({ agent: pendingModelConfirm()?.agentName ?? "", model: pendingModelConfirm()?.model ?? "" });
  const title = () => {
    const kind = pendingModelConfirm()?.kind;
    if (kind === "chat") return t("agent.modelConfirm.chatTitle");
    if (kind === "channel") return t("agent.modelConfirm.channelTitle");
    if (kind === "create") return t("agent.modelConfirm.createTitle");
    return t("agent.modelConfirm.changeTitle");
  };
  const description = () => {
    const kind = pendingModelConfirm()?.kind;
    if (kind === "chat") return t("agent.modelConfirm.chatDescription", values());
    if (kind === "channel") return t("agent.modelConfirm.channelDescription", { agents: values().agent });
    if (kind === "create") return t("agent.modelConfirm.createDescription", values());
    return t("agent.modelConfirm.changeDescription", values());
  };
  const confirmLabel = () => {
    const kind = pendingModelConfirm()?.kind;
    if (kind === "chat" || kind === "channel") return t("agent.modelConfirm.chat");
    if (kind === "create") return t("agent.modelConfirm.create");
    return t("agent.modelConfirm.change");
  };
  return (
    <ConfirmDialog
      open={pendingModelConfirm() !== null}
      tone="default"
      initialFocus="cancel"
      title={title()}
      description={description()}
      confirmLabel={confirmLabel()}
      onConfirm={() => settleModelConfirm(true)}
      onCancel={() => settleModelConfirm(false)}
    />
  );
}
