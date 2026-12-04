import { type AppLanguage, DEFAULT_APP_LANGUAGE, isAppLanguage } from "@codebot/i18n/mobile";
import * as SecureStore from "expo-secure-store";
import { create } from "zustand";

const key = "codebot.mobile.app-language.v1";
export const useAppLanguage = create<{ value: AppLanguage; ready: boolean }>(() => ({
  value: DEFAULT_APP_LANGUAGE,
  ready: false,
}));

export async function loadAppLanguage(): Promise<void> {
  if (useAppLanguage.getState().ready) return;
  try {
    const stored = await SecureStore.getItemAsync(key);
    if (isAppLanguage(stored) && !useAppLanguage.getState().ready) useAppLanguage.setState({ value: stored });
  } finally {
    useAppLanguage.setState({ ready: true });
  }
}
