import { APP_LANGUAGES, type AppLanguage } from "@codebot/contracts/app-language";

export interface AppLanguageOption {
  readonly id: AppLanguage;
  readonly label: string;
  readonly lang?: string;
}

const LABELS: Record<AppLanguage, AppLanguageOption> = {
  system: { id: "system", label: "System default" },
  en: { id: "en", label: "English", lang: "en" },
  ru: { id: "ru", label: "Русский", lang: "ru" },
  tr: { id: "tr", label: "Türkçe", lang: "tr" },
};

export const APP_LANGUAGE_OPTIONS: readonly AppLanguageOption[] = APP_LANGUAGES.map((id) => LABELS[id]);

export function appLanguageOption(id: AppLanguage): AppLanguageOption {
  return LABELS[id] ?? LABELS.system;
}

export type { AppLanguage };
