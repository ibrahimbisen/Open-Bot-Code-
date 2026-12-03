import {
  type AdvancedFeatureSettings,
  DEFAULT_ADVANCED_FEATURES,
  DEFAULT_HOST_BROWSER_SWITCH,
  type HostAdminDesktopApi,
} from "@codebot/contracts/ipc";

export function createMockAdvancedFeatures(): Pick<
  HostAdminDesktopApi,
  "getAdvancedFeatures" | "setAdvancedFeature" | "getBrowserSwitch" | "setBrowserSwitch"
> {
  let browser = { ...DEFAULT_HOST_BROWSER_SWITCH };
  let settings: AdvancedFeatureSettings = { ...DEFAULT_ADVANCED_FEATURES };
  return {
    getBrowserSwitch: async () => ({ ...browser }),
    setBrowserSwitch: async (enabled) => {
      browser = { enabled };
      return { ...browser };
    },
    getAdvancedFeatures: async () => ({ ...settings }),
    setAdvancedFeature: async ({ feature, enabled }) => {
      settings = { ...settings, [feature]: enabled };
      return { ...settings };
    },
  };
}
