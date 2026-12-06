import {
  BROWSER_AGENT_TAB_LIMIT_MAX,
  BROWSER_AGENT_TAB_LIMIT_MIN,
  isBrowserAgentTabLimit,
} from "@codebot/contracts/ipc";
import {
  Input,
  Item,
  ItemActions,
  ItemContent,
  ItemDescription,
  ItemGroup,
  ItemTitle,
  SettingsSection,
  SwitchField,
  toast,
} from "@codebot/ui";
import { useText } from "@codebot/ui/text";
import { createEffect, createSignal, createUniqueId, Show } from "solid-js";
import { type HostBrowserSettings, useAdvancedFeatures } from "../advanced/advanced-features-context";

function parseBrowserTabLimitInput(text: string): number | null {
  const trimmed = text.trim();
  if (!/^\d+$/u.test(trimmed)) return null;
  const value = Number(trimmed);
  return isBrowserAgentTabLimit(value) ? value : null;
}

export function BrowserTabLimitRow(props: { settings: HostBrowserSettings }) {
  const { t, errorMessage } = useText();
  const [pending, setPending] = createSignal(false);
  const [draft, setDraft] = createSignal("");
  const [invalid, setInvalid] = createSignal(false);
  const errorId = createUniqueId();

  createEffect(
    () => props.settings.browserTabLimit(),
    (limit) => {
      if (limit === undefined) return;
      setDraft(String(limit));
      setInvalid(false);
    },
  );

  function commitLimit(): void {
    const limit = parseBrowserTabLimitInput(draft());
    if (limit === null) {
      setInvalid(true);
      return;
    }
    setInvalid(false);
    if (limit === props.settings.browserTabLimit()) return;
    setPending(true);
    props.settings
      .changeBrowserTabLimit(limit)
      .catch((error: unknown) => toast.error(errorMessage(error, t("advanced.saveFailed")), { error }))
      .finally(() => setPending(false));
  }

  return (
    <Show when={props.settings.browserTabLimit() !== undefined && props.settings.browserEnabled()}>
      <Item data-settings-row="settings.browser.tabLimit.title" class="settings-modal-row">
        <ItemContent>
          <ItemTitle>{t("settings.browser.tabLimit.title")}</ItemTitle>
          <ItemDescription>{t("settings.browser.tabLimit.description")}</ItemDescription>
          <Show when={invalid()}>
            <p id={errorId} class="settings-modal-note" role="alert">
              {t("settings.browser.tabLimit.invalid", {
                min: BROWSER_AGENT_TAB_LIMIT_MIN,
                max: BROWSER_AGENT_TAB_LIMIT_MAX,
              })}
            </p>
          </Show>
        </ItemContent>
        <ItemActions>
          <Input
            class="settings-browser-tab-limit"
            type="number"
            inputmode="numeric"
            min={BROWSER_AGENT_TAB_LIMIT_MIN}
            max={BROWSER_AGENT_TAB_LIMIT_MAX}
            step={1}
            size="sm"
            aria-label={t("settings.browser.tabLimit.title")}
            aria-describedby={invalid() ? errorId : undefined}
            invalid={invalid()}
            disabled={!props.settings.browserTabLimitCanChange() || pending()}
            value={draft()}
            onValueChange={(value) => {
              setDraft(value);
              if (invalid() && parseBrowserTabLimitInput(value) !== null) setInvalid(false);
            }}
            onBlur={commitLimit}
            onKeyDown={(event) => {
              if (event.key === "Enter") commitLimit();
            }}
          />
        </ItemActions>
      </Item>
    </Show>
  );
}

export function BrowserSettingsSection() {
  const { t, errorMessage } = useText();
  const settings = useAdvancedFeatures().thisComputer;
  const [pending, setPending] = createSignal(false);

  async function changeBrowser(enabled: boolean): Promise<void> {
    setPending(true);
    try {
      await settings.changeBrowser(enabled);
    } catch (error) {
      toast.error(errorMessage(error, t("advanced.saveFailed")), { error });
    } finally {
      setPending(false);
    }
  }

  return (
    <Show when={settings.browserReadable() || settings.browserTabLimit() !== undefined}>
      <SettingsSection title={t("settings.browser.title")} description={t("settings.browser.description")}>
        <ItemGroup class="settings-modal-card">
          <Show when={settings.browserReadable()}>
            <SwitchField
              data-settings-row="settings.browser.agents.title"
              checked={settings.browserEnabled()}
              disabled={!settings.browserCanChange() || pending()}
              onChange={(enabled) => void changeBrowser(enabled)}
              label={t("settings.browser.agents.title")}
              description={t("settings.browser.agents.description")}
            />
          </Show>
          <BrowserTabLimitRow settings={settings} />
        </ItemGroup>
      </SettingsSection>
    </Show>
  );
}
