import type { TranslatedLocale } from "./locale";
import type { PartialTranslation } from "./message";
import { messages as en } from "./messages/en/format";
import { messages as ru } from "./messages/ru/format";
import { messages as tr } from "./messages/tr/format";

const catalogs = { en, ru, tr } as const;

export function formatTranslation(locale: TranslatedLocale): PartialTranslation<typeof en> | undefined {
  return catalogs[locale];
}
