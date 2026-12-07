import { isDynamicRecord, isOneOf } from "@codebot/contracts/runtime-values";
import {
  DEFAULT_MACHINE_PREFERENCE,
  MACHINE_PREFERENCES,
  type MachinePreference,
} from "@codebot/ui/features/servers/machine-pick";
import { createSignal } from "solid-js";

const MACHINE_PREFERENCES_KEY = "codebot:machine-preferences:v1";
const AGENT_COMPUTER_KEY = "codebot:new-agent-computer:v1";

type Preferences = Readonly<Record<string, MachinePreference>>;

function readPreferences(): Preferences {
  try {
    const parsed = JSON.parse(window.localStorage.getItem(MACHINE_PREFERENCES_KEY) ?? "{}");
    if (!isDynamicRecord(parsed)) return {};
    return Object.fromEntries(
      Object.entries(parsed).filter((entry): entry is [string, MachinePreference] =>
        isOneOf(MACHINE_PREFERENCES, entry[1]),
      ),
    );
  } catch {
    return {};
  }
}

function readComputerChoice(): string | null {
  try {
    return window.localStorage.getItem(AGENT_COMPUTER_KEY);
  } catch {
    return null;
  }
}

const [preferences, setPreferences] = createSignal<Preferences>(typeof window === "undefined" ? {} : readPreferences());
const [computerChoice, setComputerChoiceSignal] = createSignal<string | null>(
  typeof window === "undefined" ? null : readComputerChoice(),
);

function readStorageIntoSignals(event: StorageEvent): void {
  if (event.key === null || event.key === MACHINE_PREFERENCES_KEY) setPreferences(readPreferences());
  if (event.key === null || event.key === AGENT_COMPUTER_KEY) setComputerChoiceSignal(readComputerChoice());
}

if (typeof window !== "undefined") {
  window.addEventListener("storage", readStorageIntoSignals);
  import.meta.hot?.dispose(() => {
    window.removeEventListener("storage", readStorageIntoSignals);
  });
}

export function machinePreference(serverId: string): MachinePreference {
  return preferences()[serverId] ?? DEFAULT_MACHINE_PREFERENCE;
}

export function setMachinePreference(serverId: string, preference: MachinePreference): void {
  const next = { ...preferences() };
  if (preference === DEFAULT_MACHINE_PREFERENCE) delete next[serverId];
  else next[serverId] = preference;
  setPreferences(next);
  try {
    window.localStorage.setItem(MACHINE_PREFERENCES_KEY, JSON.stringify(next));
  } catch {}
}

export function newAgentComputerChoice(): string | null {
  return computerChoice();
}

export function setNewAgentComputerChoice(choice: string): void {
  setComputerChoiceSignal(choice);
  try {
    window.localStorage.setItem(AGENT_COMPUTER_KEY, choice);
  } catch {}
}
