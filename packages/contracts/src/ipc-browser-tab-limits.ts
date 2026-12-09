import { isDynamicRecord } from "./runtime-values";

export const BROWSER_TABS_PER_AGENT_CHOICES = [1, 2, 3, 5, 10, 25] as const;

export interface BrowserTabLimits {
  tabsPerAgent: number;
  closeIdleTabs: boolean;
}

export const DEFAULT_BROWSER_TAB_LIMITS: BrowserTabLimits = { tabsPerAgent: 1, closeIdleTabs: true };

export function decodeBrowserTabLimits(value: unknown): BrowserTabLimits {
  if (
    !isDynamicRecord(value) ||
    !BROWSER_TABS_PER_AGENT_CHOICES.some((choice) => choice === value.tabsPerAgent) ||
    typeof value.tabsPerAgent !== "number" ||
    typeof value.closeIdleTabs !== "boolean"
  )
    throw new Error("Invalid browser tab limits.");
  return { tabsPerAgent: value.tabsPerAgent, closeIdleTabs: value.closeIdleTabs };
}
