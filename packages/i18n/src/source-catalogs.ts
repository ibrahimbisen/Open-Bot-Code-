import type { TranslatedLocale } from "./locale";
import type { PartialTranslation } from "./message";
import { source as en } from "./messages/en/source";
import { source as ru } from "./messages/ru/source";
import { source as tr } from "./messages/tr/source";

const catalogs = { en, ru, tr } as const;

export function sourceTranslation(locale: TranslatedLocale): PartialTranslation<typeof en> | undefined {
  return catalogs[locale];
}
