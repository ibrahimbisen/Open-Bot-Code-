import type { CodeBotDesktopApi, OpenCodeServerSettings, OpenCodeServerUpdate } from "@codebot/contracts/ipc";
import type { OpenCodeServerControl } from "@codebot/ui/features/settings/OpenCodeServerSection";
import { useText } from "@codebot/ui/text";
import { createHostSetting } from "./host-setting-state";

export type OpenCodeServerCalls = Pick<
  CodeBotDesktopApi,
  "getOpenCodeServer" | "setOpenCodeServer" | "checkOpenCodeServer"
>;

const LOCAL_SERVER = "local";

export function createOpenCodeServer(
  enabled: () => boolean,
  status: () => unknown,
  calls: () => OpenCodeServerCalls = () => window.codebot,
): () => OpenCodeServerControl | undefined {
  const { t } = useText();
  const setting = createHostSetting<OpenCodeServerSettings, OpenCodeServerUpdate>({
    serverId: () => (enabled() ? LOCAL_SERVER : undefined),
    status,
    read: () => calls().getOpenCodeServer(),
    save: (update) => calls().setOpenCodeServer(update),
    loadFailed: () => t("provider.settings.openCodeServerLoadFailed"),
  });
  const control: OpenCodeServerControl = {
    get value() {
      return setting.state.value;
    },
    get pending() {
      return setting.state.pending;
    },
    get error() {
      return setting.state.error;
    },
    onSave: (update) => void setting.choose(update),
    onCheck: (input) => calls().checkOpenCodeServer(input),
  };
  return () => (enabled() ? control : undefined);
}
