import { Button, ItemGroup, SettingsSection, Spinner, SwitchField } from "@codebot/ui";
import { useText } from "@codebot/ui/text";
import type { JSX } from "@solidjs/web";
import { For, Match, onSettled, Show, Switch } from "solid-js";
import type { VelmSettingRow, VelmSettings } from "./velm-embed-protocol";
import {
  changeVelmSetting,
  refreshVelmSettings,
  requestVelmStart,
  velmSettingPending,
  velmSettings,
  velmSettingsPhase,
  velmSettingValue,
} from "./velm-settings";

interface VelmSettingsGroup {
  readonly title: string;
  readonly rows: readonly VelmSettingRow[];
}

function groupsOf(settings: VelmSettings): VelmSettingsGroup[] {
  const groups: { title: string; rows: VelmSettingRow[] }[] = [];
  for (const row of settings.rows) {
    const group = groups.find((known) => known.title === row.section);
    if (group) group.rows.push(row);
    else groups.push({ title: row.section, rows: [row] });
  }
  return groups;
}

export function SettingsVelmTab(props: { onOpenVelm: (source: HTMLElement) => void }): JSX.Element {
  const { t } = useText();

  onSettled(() => {
    requestVelmStart();
    refreshVelmSettings();
  });

  const ready = () => velmSettingsPhase() === "ready";

  return (
    <Show
      when={velmSettings()}
      fallback={
        <Switch
          fallback={
            <div class="settings-modal-note velm-settings-wait" role="status">
              <Spinner size="sm" />
              {t("velm.settings.starting")}
            </div>
          }
        >
          <Match when={velmSettingsPhase() === "unavailable"}>
            <div class="velm-settings-wait">
              <p class="settings-modal-note" role="alert">
                {t("velm.settings.unavailable")}
              </p>
              <Button
                type="button"
                variant="outline"
                size="sm"
                onClick={(event) => props.onOpenVelm(event.currentTarget)}
              >
                {t("velm.settings.openVelm")}
              </Button>
            </div>
          </Match>
        </Switch>
      }
    >
      {(settings) => (
        <>
          <Show when={settings().error}>
            {(error) => (
              <p class="settings-modal-note" role="alert">
                {error()}
              </p>
            )}
          </Show>
          <For each={groupsOf(settings())}>
            {(group) => (
              <SettingsSection title={group.title || t("velm.title")}>
                <ItemGroup class="settings-modal-card">
                  <For each={group.rows}>
                    {(row) => (
                      <SwitchField
                        data-settings-row={`velm.${row.key}`}
                        checked={velmSettingValue(row.key) ?? row.fallback}
                        disabled={!ready() || velmSettingPending(row.key)}
                        onChange={(on) => changeVelmSetting(row.key, on)}
                        label={row.label}
                        description={row.description}
                      />
                    )}
                  </For>
                </ItemGroup>
              </SettingsSection>
            )}
          </For>
        </>
      )}
    </Show>
  );
}
