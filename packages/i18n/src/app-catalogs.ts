import type { TranslatedLocale } from "./locale";
import type { PartialTranslation } from "./message";
import { type AppMessages, en } from "./messages/en/index";
import { ru } from "./messages/ru/index";
import { tr } from "./messages/tr/index";

const catalogs = { en, ru, tr } as const;

export function appTranslation(locale: TranslatedLocale): PartialTranslation<AppMessages> | undefined {
  return catalogs[locale];
}
