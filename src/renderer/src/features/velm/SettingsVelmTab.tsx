import { Button, ItemGroup, SettingsSection, Spinner, SwitchField } from "@codebot/ui";
import { useText } from "@codebot/ui/text";
import type { JSX } from "@solidjs/web";
import { For, onSettled, Show } from "solid-js";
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
import "./velm.css";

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
        <SettingsSection title={t("velm.title")}>
          <Show
            when={velmSettingsPhase() === "unavailable"}
            fallback={
              <p class="settings-modal-note velm-settings-state" role="status">
                <Spinner size="sm" />
                {t("velm.settings.starting")}
              </p>
            }
          >
            <div class="velm-settings-state">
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
          </Show>
        </SettingsSection>
      }
    >
      {(settings) => (
        <For each={groupsOf(settings())}>
          {(group, index) => (
            <SettingsSection title={group.title || t("velm.title")}>
              <Show when={index() === 0 && settings().error}>
                {(error) => (
                  <p class="settings-modal-note" role="alert">
                    {error()}
                  </p>
                )}
              </Show>
              <ItemGroup class="settings-modal-card">
                <For each={group.rows}>
                  {(row) => (
                    <SwitchField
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
      )}
    </Show>
  );
}
