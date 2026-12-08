import { DEFAULT_HOST_BROWSER_SWITCH, decodeHostBrowserSwitch, type HostBrowserSwitch } from "@codebot/contracts/ipc";
import { isDynamicRecord } from "@codebot/contracts/runtime-values";
import { Effect } from "effect";
import type { BrowserHost } from "../backend/browser-host";
import { PreferenceStore } from "./preference-file";

export const BROWSER_SWITCH_PREFERENCE_FILE = "codebot-browser-switch-v1.json";

export type BrowserSwitchPreferenceStore = PreferenceStore<HostBrowserSwitch>;

export function createBrowserSwitchPreferenceStore(path: string): BrowserSwitchPreferenceStore {
  return new PreferenceStore({
    path,
    defaultValue: { ...DEFAULT_HOST_BROWSER_SWITCH },
    decode: (parsed) =>
      isDynamicRecord(parsed) && parsed.version === 1 && typeof parsed.enabled === "boolean"
        ? decodeHostBrowserSwitch(parsed)
        : null,
  });
}

export type BrowserSwitchControl = ReturnType<typeof browserSwitchControl>;

export function browserSwitchControl(store: BrowserSwitchPreferenceStore, browser: Pick<BrowserHost, "closeAll">) {
  return {
    get: (): HostBrowserSwitch => store.get(),
    set: Effect.fn("BrowserSwitch.set")(function* (enabled: boolean) {
      const next = yield* store.set({ enabled });
      if (!next.enabled) yield* browser.closeAll();
      return next;
    }),
  };
}
