import type { AppTranslate } from "@codebot/i18n";
import { Bot } from "@codebot/ui";
import { Show } from "solid-js";
import { useText } from "../../text";

/** `0` means subagents run but their number is not known here. */
export function runningSubagentsLabel(count: number, t: AppTranslate): string {
  return count > 0 ? t("sidebar.state.subagents", { count }) : t("sidebar.state.subagentsUnknown");
}

/** A bot icon and the number of an agent's running subagents. */
export function RunningSubagents(props: { count: number }) {
  const { t } = useText();
  const label = () => runningSubagentsLabel(props.count, t);
  return (
    <span class="running-subagents" role="img" aria-label={label()} title={label()}>
      <Bot aria-hidden="true" />
      <Show when={props.count > 0}>
        <span aria-hidden="true">{props.count}</span>
      </Show>
    </span>
  );
}
