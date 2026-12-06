import type { BrowserTab } from "@codebot/contracts/ipc";
import { Button, Eye, Globe2, IconButton, X } from "@codebot/ui";
import { timeAgo } from "@codebot/ui/features/crm/crm-model";
import { PageHeader } from "@codebot/ui/features/window/PageHeader";
import { useText } from "@codebot/ui/text";
import type { JSX } from "@solidjs/web";
import { createMemo, createSignal, For, onSettled, Show } from "solid-js";
import { actionToast } from "../../action-toast";
import { useNavigation } from "../../navigation";
import { useAdvancedFeatures } from "../advanced/advanced-features-context";
import { useAgents } from "../agents/agents-context";
import { useConversationController } from "../conversation/conversation-controller-context";
import { useServers } from "../servers/servers-context";
import { createPageHeaderFrame } from "../window/page-header-frame";
import { useWindowPage } from "../window/window-page-context";
import { useBrowserTabs } from "./browser-context";
import { browserPort } from "./browser-port";
import { ownsBrowserTab } from "./browser-window-model";

const REFRESH_MS = 15_000;

function agentOwned(tab: BrowserTab): boolean {
  return tab.ownerAgentId !== null || tab.ownerThreadId !== null;
}

function shortAddress(url: string): string {
  try {
    const parsed = new URL(url);
    return `${parsed.host}${parsed.pathname === "/" ? "" : parsed.pathname}`;
  } catch {
    return url;
  }
}

export function BrowsersPage(): JSX.Element {
  const { t, errorMessage, locale } = useText();
  const windowPage = useWindowPage();
  const advanced = useAdvancedFeatures();
  const browserTabs = useBrowserTabs();
  const { activeServer } = useServers();
  const { agentList } = useAgents();
  const { selectAgent } = useNavigation();
  const { setBrowserTakeoverPageRequest } = useConversationController();
  const headerFrame = createPageHeaderFrame();
  const [now, setNow] = createSignal(Date.now());
  const [closing, setClosing] = createSignal<ReadonlySet<string>>(new Set());
  const [turningOn, setTurningOn] = createSignal(false);

  const supported = () => browserTabs.supportsBrowser(activeServer());
  const tabs = createMemo(() =>
    [...browserTabs.browserTabs()].sort((left, right) => (right.lastUsedAt ?? 0) - (left.lastUsedAt ?? 0)),
  );
  const agentTabCount = () => tabs().filter(agentOwned).length;
  const ownerOf = (tab: BrowserTab) => agentList().find((agent) => ownsBrowserTab(agent, tab));

  function refresh(): void {
    setNow(Date.now());
    if (!supported()) return;
    const load = browserTabs.beginBrowserLoad();
    browserTabs.loadDisplayState(activeServer()).then(load, () => undefined);
  }

  onSettled(() => {
    refresh();
    const timer = window.setInterval(refresh, REFRESH_MS);
    return () => window.clearInterval(timer);
  });

  async function close(tabIds: readonly string[]): Promise<void> {
    setClosing((current) => new Set([...current, ...tabIds]));
    try {
      const results = await Promise.allSettled(tabIds.map((tabId) => browserPort().browser.close(tabId)));
      const failed = results.find((result): result is PromiseRejectedResult => result.status === "rejected");
      if (failed) actionToast.error(errorMessage(failed.reason, t("browser.page.closeFailed")));
    } finally {
      setClosing((current) => new Set([...current].filter((tabId) => !tabIds.includes(tabId))));
      refresh();
    }
  }

  function view(tab: BrowserTab): void {
    const owner = ownerOf(tab);
    if (!owner) return;
    windowPage.showAgents();
    if (selectAgent(owner.id)) setBrowserTakeoverPageRequest({ agentId: owner.id, tabId: tab.id });
  }

  async function turnOn(): Promise<void> {
    setTurningOn(true);
    try {
      await advanced.changeBrowser(true);
    } catch (error) {
      actionToast.error(errorMessage(error, t("advanced.saveFailed")));
    } finally {
      setTurningOn(false);
    }
  }

  const status = (tab: BrowserTab) => {
    if (tab.sleeping) return t("browser.page.status.sleeping");
    return tab.shown ? t("browser.page.status.visible") : t("browser.page.status.hidden");
  };

  return (
    <section class="browsers-page" aria-label={t("browser.page.title")}>
      <PageHeader title={t("browser.page.title")} onBack={windowPage.closeBrowsers} frame={headerFrame()}>
        <Show when={advanced.browserEnabled() && tabs().length > 0}>
          <Button
            size="sm"
            variant="secondary"
            disabled={closing().size > 0}
            onClick={() => void close(tabs().map((tab) => tab.id))}
          >
            {t("browser.page.closeAll")}
          </Button>
        </Show>
      </PageHeader>
      <div class="browsers-page-body">
        <Show
          when={advanced.browserEnabled()}
          fallback={
            <div class="file-list-message" role="status">
              <Globe2 class="live-pages-message-icon" aria-hidden="true" />
              <p class="file-list-message-title">{t("browser.page.off.title")}</p>
              <p class="file-list-message-description">{t("browser.page.off.description")}</p>
              <Show when={advanced.browserCanChange()}>
                <Button size="sm" loading={turningOn()} onClick={() => void turnOn()}>
                  {t("browser.page.off.turnOn")}
                </Button>
              </Show>
            </div>
          }
        >
          <p class="browsers-page-summary" role="status">
            <Show
              when={advanced.browserTabLimit()}
              fallback={t("browser.page.summaryNoLimit", { count: agentTabCount() })}
            >
              {(limit) => t("browser.page.summary", { open: agentTabCount(), limit: limit() })}
            </Show>
          </p>
          <Show
            when={tabs().length > 0}
            fallback={
              <div class="file-list-message" role="status">
                <Globe2 class="live-pages-message-icon" aria-hidden="true" />
                <p class="file-list-message-title">{t("browser.page.empty")}</p>
                <p class="file-list-message-description">{t("browser.page.emptyDetail")}</p>
              </div>
            }
          >
            <ul class="browsers-page-list" aria-label={t("browser.page.title")}>
              <For each={tabs()} keyed={(tab) => tab.id}>
                {(tab) => (
                  <li class="browsers-page-row">
                    <Globe2 class="browsers-page-row-icon" aria-hidden="true" />
                    <div class="browsers-page-row-text">
                      <span class="browsers-page-row-title">{tab().title}</span>
                      <span class="browsers-page-row-url">{shortAddress(tab().url)}</span>
                      <span class="browsers-page-row-meta">
                        {[
                          ownerOf(tab())?.name ??
                            t(agentOwned(tab()) ? "browser.page.unknownAgent" : "browser.page.noAgent"),
                          tab().lastUsedAt === undefined
                            ? null
                            : t("browser.page.lastUsed", {
                                time: timeAgo(locale(), new Date(tab().lastUsedAt ?? 0).toISOString(), now()),
                              }),
                          status(tab()),
                        ]
                          .filter(Boolean)
                          .join(" · ")}
                      </span>
                    </div>
                    <div class="browsers-page-row-actions">
                      <Show when={ownerOf(tab())}>
                        <IconButton variant="ghost" label={t("browser.page.view")} onClick={() => view(tab())}>
                          <Eye aria-hidden="true" />
                        </IconButton>
                      </Show>
                      <IconButton
                        variant="ghost"
                        label={t("browser.page.close")}
                        disabled={closing().has(tab().id)}
                        onClick={() => void close([tab().id])}
                      >
                        <X aria-hidden="true" />
                      </IconButton>
                    </div>
                  </li>
                )}
              </For>
            </ul>
          </Show>
        </Show>
      </div>
    </section>
  );
}
