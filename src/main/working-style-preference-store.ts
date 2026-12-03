import { isWorkingStyleSettings, type WorkingStyleSettings } from "@codebot/contracts/ipc";
import { isDynamicRecord } from "@codebot/contracts/runtime-values";
import { sourceText } from "@codebot/i18n/source";
import { PreferenceStore } from "./preference-file";

export const WORKING_STYLE_PREFERENCE_FILE = "codebot-working-style-v1.json";

export type WorkingStylePreferenceStore = PreferenceStore<WorkingStyleSettings>;

export function createWorkingStylePreferenceStore(path: string): WorkingStylePreferenceStore {
  return new PreferenceStore<WorkingStyleSettings>({
    path,
    defaultValue: { style: null },
    decode: (parsed) =>
      isDynamicRecord(parsed) && parsed.version === 1 && isWorkingStyleSettings(parsed)
        ? { style: parsed.style }
        : null,
  });
}

export function parseWorkingStyleSettings(value: unknown): WorkingStyleSettings {
  if (!isWorkingStyleSettings(value)) throw new Error(sourceText("error.project.workingStyleInvalid"));
  return { style: value.style === null ? null : value.style.trim() };
}
