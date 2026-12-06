import { type ClaudeChromeSetting, DEFAULT_CLAUDE_CHROME } from "@codebot/contracts/ipc";
import { isBoolean, isDynamicRecord } from "@codebot/contracts/runtime-values";
import { Effect } from "effect";
import { PreferenceStore } from "./preference-file";

export type ClaudeChromePreferenceStore = PreferenceStore<ClaudeChromeSetting>;

export function createClaudeChromePreferenceStore(path: string): ClaudeChromePreferenceStore {
  return new PreferenceStore({
    path,
    defaultValue: DEFAULT_CLAUDE_CHROME,
    decode: (parsed) =>
      isDynamicRecord(parsed) && parsed.version === 1 && isBoolean(parsed.enabled) ? { enabled: parsed.enabled } : null,
  });
}

export type ClaudeChromeControl = ReturnType<typeof claudeChromeControl>;

export function claudeChromeControl(store: ClaudeChromePreferenceStore, changed: () => void) {
  return {
    get: () => store.get(),
    set: Effect.fn("ClaudeChrome.set")(function* (enabled: boolean) {
      const before = store.get().enabled;
      const next = yield* store.set({ enabled });
      if (before !== enabled) changed();
      return next;
    }),
  };
}
