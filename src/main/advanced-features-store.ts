import {
  type AdvancedFeatureSettings,
  DEFAULT_ADVANCED_FEATURES,
  normalizeAdvancedFeatures,
  type SetAdvancedFeatureInput,
} from "@codebot/contracts/ipc";
import { isDynamicRecord } from "@codebot/contracts/runtime-values";
import { Effect } from "effect";
import { PreferenceStore } from "./preference-file";

export const ADVANCED_FEATURES_PREFERENCE_FILE = "codebot-advanced-features-v1.json";

type StoredAdvancedFeatures = AdvancedFeatureSettings & { remoteDesktopChosen: boolean };

export type AdvancedFeaturesPreferenceStore = PreferenceStore<StoredAdvancedFeatures>;

export function createAdvancedFeaturesPreferenceStore(path: string): AdvancedFeaturesPreferenceStore {
  return new PreferenceStore({
    path,
    defaultValue: { ...DEFAULT_ADVANCED_FEATURES, remoteDesktopChosen: false },
    decode: decodeStoredAdvancedFeatures,
  });
}

function decodeStoredAdvancedFeatures(parsed: unknown): StoredAdvancedFeatures | null {
  if (!isDynamicRecord(parsed) || parsed.version !== 1) return null;
  const settings = normalizeAdvancedFeatures(parsed);
  const remoteDesktopChosen = parsed.remoteDesktopChosen === true;
  return {
    ...settings,
    remoteDesktop: remoteDesktopChosen ? settings.remoteDesktop : DEFAULT_ADVANCED_FEATURES.remoteDesktop,
    remoteDesktopChosen,
  };
}

function withoutChoiceMarker({ remoteDesktopChosen: _chosen, ...settings }: StoredAdvancedFeatures) {
  return settings;
}

export type AdvancedFeaturesControl = ReturnType<typeof advancedFeaturesControl>;

export function advancedFeaturesControl(store: AdvancedFeaturesPreferenceStore) {
  return {
    get: (): AdvancedFeatureSettings => withoutChoiceMarker(store.get()),
    set: Effect.fn("AdvancedFeatures.set")(function* ({ feature, enabled }: SetAdvancedFeatureInput) {
      const stored = yield* store.update((current) => ({
        ...current,
        [feature]: enabled,
        remoteDesktopChosen: current.remoteDesktopChosen || feature === "remoteDesktop",
      }));
      return withoutChoiceMarker(stored);
    }),
  };
}
