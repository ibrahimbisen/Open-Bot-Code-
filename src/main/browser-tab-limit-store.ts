import {
  DEFAULT_HOST_BROWSER_TAB_LIMIT,
  decodeHostBrowserTabLimit,
  type HostBrowserTabLimit,
} from "@codebot/contracts/ipc";
import { isDynamicRecord } from "@codebot/contracts/runtime-values";
import { Effect } from "effect";
import type { BrowserHost } from "../backend/browser-host";
import { PreferenceStore } from "./preference-file";

export const BROWSER_TAB_LIMIT_PREFERENCE_FILE = "codebot-browser-tab-limit-v1.json";

export type BrowserTabLimitPreferenceStore = PreferenceStore<HostBrowserTabLimit>;

export function createBrowserTabLimitPreferenceStore(path: string): BrowserTabLimitPreferenceStore {
  return new PreferenceStore({
    path,
    defaultValue: { ...DEFAULT_HOST_BROWSER_TAB_LIMIT },
    decode: (parsed) => {
      if (!isDynamicRecord(parsed) || parsed.version !== 1) return null;
      try {
        return decodeHostBrowserTabLimit(parsed);
      } catch {
        return null;
      }
    },
  });
}

export type BrowserTabLimitControl = ReturnType<typeof browserTabLimitControl>;

export function browserTabLimitControl(
  store: BrowserTabLimitPreferenceStore,
  browser: Pick<BrowserHost, "applyAgentTabLimit">,
) {
  return {
    get: (): HostBrowserTabLimit => store.get(),
    set: Effect.fn("BrowserTabLimit.set")(function* (limit: number) {
      const next = yield* store.set({ limit });
      yield* browser.applyAgentTabLimit();
      return next;
    }),
  };
}
