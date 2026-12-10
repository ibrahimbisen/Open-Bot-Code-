import { Button, ItemGroup, SettingsSection, Spinner, SwitchField } from "@codebot/ui";
import { useText } from "@codebot/ui/text";
import type { JSX } from "@solidjs/web";
import { For, onSettled, Show } from "solid-js";
import type { VelmSettingKey, VelmSettings } from "./velm-embed-protocol";
import {
  changeVelmSetting,
  refreshVelmSettings,
  requestVelmStart,
  velmSettings,
  velmSettingsPhase,
  velmSettingValue,
} from "./velm-settings";
import "./velm.css";

function sectionsOf(settings: VelmSettings): string[] {
  return [...new Set(settings.rows.map((row) => row.section))];
}

function keysIn(settings: VelmSettings, section: string): VelmSettingKey[] {
  return settings.rows.filter((row) => row.section === section).map((row) => row.key);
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
      {(settings) => {
        const rowOf = (key: VelmSettingKey) => settings().rows.find((row) => row.key === key);
        return (
          <For each={sectionsOf(settings())}>
            {(section, index) => (
              <SettingsSection title={section || t("velm.title")}>
                <Show when={index() === 0 && settings().error}>
                  {(error) => (
                    <p class="settings-modal-note" role="alert">
                      {error()}
                    </p>
                  )}
                </Show>
                <ItemGroup class="settings-modal-card">
                  <For each={keysIn(settings(), section)}>
                    {(key) => (
                      <SwitchField
                        checked={velmSettingValue(key) ?? rowOf(key)?.fallback ?? false}
                        disabled={!ready()}
                        onChange={(on) => changeVelmSetting(key, on)}
                        label={rowOf(key)?.label ?? key}
                        description={rowOf(key)?.description}
                      />
                    )}
                  </For>
                </ItemGroup>
              </SettingsSection>
            )}
          </For>
        );
      }}
    </Show>
  );
}
