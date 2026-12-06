import type { CodeBotDesktopApi } from "@codebot/contracts/ipc";
import type { ProviderClaudeChrome } from "@codebot/ui/features/settings/ProviderSettingsPage";
import { useText } from "@codebot/ui/text";
import { createHostSetting } from "./host-setting-state";

export type HostClaudeChromeCalls = Pick<CodeBotDesktopApi["hostAdmin"], "getClaudeChrome" | "setClaudeChrome">;

export interface HostClaudeChromeOptions {
  calls?: HostClaudeChromeCalls;
}

export interface ProviderClaudeChromeSource extends HostClaudeChromeOptions {
  serverId: string;
  remote: boolean;
}

export function createProviderClaudeChrome(
  source: () => ProviderClaudeChromeSource | undefined,
  status: () => unknown,
): () => ProviderClaudeChrome | undefined {
  const { t } = useText();
  const calls = (): HostClaudeChromeCalls => source()?.calls ?? window.codebot.hostAdmin;
  const setting = createHostSetting<boolean, boolean>({
    serverId: () => source()?.serverId,
    status,
    read: async (serverId) => (await calls().getClaudeChrome(serverId)).enabled,
    save: async (enabled, serverId) => (await calls().setClaudeChrome(enabled, serverId)).enabled,
    loadFailed: () => t("provider.settings.claudeChromeLoadFailed"),
  });
  const chrome: ProviderClaudeChrome = {
    get value() {
      return setting.state.value;
    },
    get pending() {
      return setting.state.pending;
    },
    get error() {
      return setting.state.error;
    },
    get remote() {
      return source()?.remote === true;
    },
    onChange: (next) => void setting.choose(next),
  };
  return () => (source() ? chrome : undefined);
}
