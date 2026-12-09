import type { TranslatedLocale } from "./locale";
import type { PartialTranslation } from "./message";
import { type AppMobileMessages, enMobile } from "./messages/en/mobile";
import { ruMobile } from "./messages/ru/mobile";
import { trMobile } from "./messages/tr/mobile";

const catalogs = {
  en: enMobile,
  ru: ruMobile,
  tr: trMobile,
} as const;

export function mobileCatalog(locale: TranslatedLocale): PartialTranslation<AppMobileMessages> {
  return catalogs[locale];
}
