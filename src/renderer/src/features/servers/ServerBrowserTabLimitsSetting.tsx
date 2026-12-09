import { BROWSER_TABS_PER_AGENT_CHOICES, type BrowserTabLimits, type CodeBotDesktopApi } from "@codebot/contracts/ipc";
import {
  Item,
  ItemActions,
  ItemContent,
  ItemDescription,
  ItemGroup,
  ItemTitle,
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
  SettingsSection,
  Switch,
} from "@codebot/ui";
import { useText } from "@codebot/ui/text";
import { createEffect, createSignal, Show, untrack } from "solid-js";

export type HostBrowserTabLimitsCalls = Pick<
  CodeBotDesktopApi["hostAdmin"],
  "getBrowserTabLimits" | "setBrowserTabLimits"
>;

export interface ServerBrowserTabLimitsOptions {
  calls?: HostBrowserTabLimitsCalls;
}

const lastLimits = new Map<string, BrowserTabLimits>();

export function ServerBrowserTabLimitsSetting(
  props: ServerBrowserTabLimitsOptions & {
    serverId: string;
    disabled: boolean;
    menuMount: HTMLElement | undefined;
    run: (key: string, action: () => Promise<void>) => Promise<boolean>;
  },
) {
  const { t, errorMessage } = useText();
  const calls = (): HostBrowserTabLimitsCalls => props.calls ?? window.codebot.hostAdmin;
  const [limits, setLimits] = createSignal<BrowserTabLimits | null>(null);
  const [loadError, setLoadError] = createSignal<string | null>(null);
  let generation = 0;

  createEffect(
    () => props.serverId,
    (serverId) => {
      const current = ++generation;
      setLimits(lastLimits.get(serverId) ?? null);
      setLoadError(null);
      untrack(calls)
        .getBrowserTabLimits(serverId)
        .then(
          (next) => {
            if (current !== generation) return;
            lastLimits.set(serverId, next);
            setLimits(next);
          },
          (error: unknown) => {
            if (current === generation) {
              lastLimits.delete(serverId);
              setLimits(null);
              setLoadError(errorMessage(error, t("server.settings.browserTabLimitsLoadFailed")));
            }
          },
        );
    },
  );

  function change(update: Partial<BrowserTabLimits>): void {
    const current = limits();
    if (!current) return;
    const wanted = { ...current, ...update };
    if (wanted.tabsPerAgent === current.tabsPerAgent && wanted.closeIdleTabs === current.closeIdleTabs) return;
    const serverId = props.serverId;
    const request = ++generation;
    void props.run("browserTabLimits", async () => {
      const next = await calls().setBrowserTabLimits(wanted, serverId);
      lastLimits.set(serverId, next);
      if (request === generation) setLimits(next);
    });
  }

  return (
    <SettingsSection title={t("server.settings.browserTabsCard")}>
      <ItemGroup class="settings-modal-card">
        <Item>
          <ItemContent>
            <ItemTitle id="server-settings-tabs-per-agent-label">{t("server.settings.tabsPerAgent")}</ItemTitle>
            <ItemDescription>{loadError() ?? t("server.settings.tabsPerAgentDescription")}</ItemDescription>
          </ItemContent>
          <Show when={limits()}>
            {(current) => (
              <ItemActions>
                <Select<number>
                  class="settings-modal-select"
                  options={[...BROWSER_TABS_PER_AGENT_CHOICES]}
                  value={current().tabsPerAgent}
                  disabled={props.disabled}
                  placement="bottom-end"
                  onChange={(tabsPerAgent) => tabsPerAgent !== null && change({ tabsPerAgent })}
                  itemComponent={(item) => <SelectItem item={item.item}>{String(item.item.rawValue)}</SelectItem>}
                >
                  <SelectTrigger size="sm" aria-labelledby="server-settings-tabs-per-agent-label">
                    <SelectValue<number>>{(state) => String(state.selectedOption() ?? "")}</SelectValue>
                  </SelectTrigger>
                  <SelectContent mount={props.menuMount} />
                </Select>
              </ItemActions>
            )}
          </Show>
        </Item>
        <Item>
          <ItemContent>
            <ItemTitle id="server-settings-close-idle-tabs-label">{t("server.settings.closeIdleTabs")}</ItemTitle>
            <ItemDescription>{t("server.settings.closeIdleTabsDescription")}</ItemDescription>
          </ItemContent>
          <Show when={limits()}>
            {(current) => (
              <ItemActions>
                <Switch
                  checked={current().closeIdleTabs}
                  disabled={props.disabled}
                  onChange={(closeIdleTabs) => change({ closeIdleTabs })}
                  aria-labelledby="server-settings-close-idle-tabs-label"
                />
              </ItemActions>
            )}
          </Show>
        </Item>
      </ItemGroup>
    </SettingsSection>
  );
}
