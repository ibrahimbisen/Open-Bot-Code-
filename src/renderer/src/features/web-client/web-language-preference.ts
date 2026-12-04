import { type AppLanguage, DEFAULT_APP_LANGUAGE, isAppLanguage } from "@codebot/contracts/app-language";

const STORAGE_KEY = "codebot.web.language";

export function savedWebLanguage(storage?: Pick<Storage, "getItem">): AppLanguage {
  try {
    const value = (storage ?? window.localStorage).getItem(STORAGE_KEY);
    return isAppLanguage(value) ? value : DEFAULT_APP_LANGUAGE;
  } catch {
    return DEFAULT_APP_LANGUAGE;
  }
}
