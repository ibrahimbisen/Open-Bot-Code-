import { type AgentProviderId, type CodeBotDesktopApi, isProviderInstanceProvider } from "@codebot/contracts/ipc";
import type { ProviderInstanceControl } from "@codebot/ui/features/settings/ProviderSettingsPage";

export type HostProviderInstanceCalls = Pick<
  CodeBotDesktopApi["hostAdmin"],
  "getProviderInstance" | "setProviderInstance"
>;

export interface HostProviderInstanceOptions {
  calls?: HostProviderInstanceCalls;
}

export interface ProviderInstanceSource extends HostProviderInstanceOptions {
  serverId: string;
}

export function createProviderInstances(
  source: () => ProviderInstanceSource | undefined,
): () => ((provider: AgentProviderId) => ProviderInstanceControl | undefined) | undefined {
  function open(provider: AgentProviderId): ProviderInstanceControl | undefined {
    const current = source();
    if (!current || !isProviderInstanceProvider(provider)) return undefined;
    const calls = current.calls ?? window.codebot.hostAdmin;
    return {
      load: (accountId) => calls.getProviderInstance({ provider, accountId }, current.serverId),
      save: (update) => calls.setProviderInstance({ ...update, provider }, current.serverId),
    };
  }
  return () => (source() ? open : undefined);
}
