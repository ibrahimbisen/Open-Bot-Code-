import { useText } from "@codebot/ui/text";
import { Loading, Match, Show, Switch } from "solid-js";
import { AgentUsagePanel, CrmPage, LibraryPanel, LivePagesPage, WorkflowsPage } from "../../lazy-views";
import { SkillsMarketplace } from "../../WorkspaceOverlays";
import { SchedulePanel } from "../schedule/SchedulePanel";
import { useServers } from "../servers/servers-context";
import { UsageMachine } from "../usage/UsageMachine";
import { useUsage } from "../usage/usage-context";
import { SettingsPage } from "./SettingsPage";
import { type SettingsKind, useWindowPage } from "./window-page-context";

export function WindowPageView() {
  const { t } = useText();
  const windowPage = useWindowPage();
  const usage = useUsage();
  const { servers } = useServers();
  const settingsKind = (): SettingsKind | null => {
    const page = windowPage.page();
    if (page === "settings") return "personal";
    return page === "server-settings" ? "server" : null;
  };
  const hostName = (serverId: string) =>
    servers().find((server) => server.id === serverId)?.name ?? t("app.page.serverFallback");
  const livePages = () => windowPage.page() === "livePages";
  return (
    <Show
      when={windowPage.page() !== "pricing"}
      fallback={<div class="window-page-portal" ref={windowPage.setPricingMount} />}
    >
      <Show
        when={settingsKind() || livePages() ? null : usage.state.serverId}
        fallback={
          <Show
            when={settingsKind()}
            keyed
            fallback={
              <Show when={livePages()} fallback={<SkillsMarketplace />}>
                <Loading>
                  <LivePagesPage />
                </Loading>
              </Show>
            }
          >
            {(kind) => <SettingsPage kind={kind} />}
          </Show>
        }
      >
        {(serverId) => (
          <Switch
            fallback={
              <Loading>
                <AgentUsagePanel
                  serverId={serverId()}
                  hostName={hostName(serverId())}
                  agentId={usage.state.agentId}
                  onBack={usage.closeUsage}
                  machine={<UsageMachine serverId={serverId()} />}
                />
              </Loading>
            }
          >
            <Match when={usage.state.view === "schedule"}>
              <SchedulePanel serverId={serverId()} hostName={hostName(serverId())} onBack={usage.closeUsage} />
            </Match>
            <Match when={usage.state.view === "workflows"}>
              <Loading>
                <WorkflowsPage serverId={serverId()} />
              </Loading>
            </Match>
            <Match when={usage.state.view === "library"}>
              <Loading>
                <LibraryPanel serverId={serverId()} />
              </Loading>
            </Match>
            <Match when={usage.state.view === "crm"}>
              <Loading>
                <CrmPage serverId={serverId()} />
              </Loading>
            </Match>
          </Switch>
        )}
      </Show>
    </Show>
  );
}
