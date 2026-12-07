import { type MachineMetrics, machineMetricPercent } from "@codebot/contracts/ipc";
import type { AppTextKey } from "@codebot/i18n";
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
} from "@codebot/ui";
import { MACHINE_PREFERENCES, type MachinePreference } from "@codebot/ui/features/servers/machine-pick";
import { useText } from "@codebot/ui/text";
import { createEffect, createSignal, Show } from "solid-js";
import { machinePreference, setMachinePreference } from "./machine-preferences";
import { useServers } from "./servers-context";

const PREFERENCE_LABEL = {
  prefer: "server.settings.machinePickPrefer",
  normal: "server.settings.machinePickNormal",
  less: "server.settings.machinePickLess",
  manual: "server.settings.machinePickManual",
} as const satisfies Record<MachinePreference, AppTextKey>;

export function ServerMachinePickSetting(props: {
  serverId: string;
  online: boolean;
  menuMount: HTMLElement | undefined;
}) {
  const { t } = useText();
  const [metrics, setMetrics] = createSignal<MachineMetrics | null>(null);
  const { servers } = useServers();
  const shown = () => servers().filter((server) => !server.hidden).length > 1;

  createEffect(
    () => ({ serverId: props.serverId, online: props.online && shown() }),
    ({ serverId, online }) => {
      setMetrics(null);
      if (!online) return;
      let current = true;
      window.codebot.storage.getMachineMetrics(serverId).then(
        (next) => {
          if (current) setMetrics(next);
        },
        () => undefined,
      );
      return () => {
        current = false;
      };
    },
  );

  const loadText = () => {
    const current = metrics();
    const cpu = current ? machineMetricPercent(current, "cpu") : null;
    const memory = current ? machineMetricPercent(current, "memory") : null;
    if (!current || cpu === null || memory === null) return t("server.settings.machinePickNoLoad");
    const gpu = current.gpuPercent;
    return gpu === undefined || gpu === null
      ? t("server.settings.machinePickLoad", { cpu, memory })
      : t("server.settings.machinePickLoadGpu", { cpu, memory, gpu });
  };

  return (
    <Show when={shown()}>
      <SettingsSection title={t("server.settings.machinePickTitle")}>
        <ItemGroup class="settings-modal-card">
          <Item>
            <ItemContent>
              <ItemTitle id="server-settings-machine-pick-label">{t("server.settings.machinePick")}</ItemTitle>
              <ItemDescription>{t("server.settings.machinePickDescription")}</ItemDescription>
              <ItemDescription>{loadText()}</ItemDescription>
            </ItemContent>
            <ItemActions>
              <Select<MachinePreference>
                class="settings-modal-select"
                options={[...MACHINE_PREFERENCES]}
                value={machinePreference(props.serverId)}
                placement="bottom-end"
                onChange={(next) => {
                  if (next !== null) setMachinePreference(props.serverId, next);
                }}
                itemComponent={(item) => (
                  <SelectItem item={item.item}>{t(PREFERENCE_LABEL[item.item.rawValue])}</SelectItem>
                )}
              >
                <SelectTrigger size="sm" aria-labelledby="server-settings-machine-pick-label">
                  <SelectValue<MachinePreference>>
                    {(state) => t(PREFERENCE_LABEL[state.selectedOption() ?? "normal"])}
                  </SelectValue>
                </SelectTrigger>
                <SelectContent mount={props.menuMount} />
              </Select>
            </ItemActions>
          </Item>
        </ItemGroup>
      </SettingsSection>
    </Show>
  );
}
