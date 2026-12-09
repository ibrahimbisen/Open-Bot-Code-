import type { appTranslation as AppTranslation } from "./app-catalogs";
import type { formatTranslation as FormatTranslation } from "./format-catalogs";
import type { TranslatedLocale } from "./locale";
import type { loadLocale as LoadLocale, localeLoaded as LocaleLoaded } from "./locale-loading";
import { messages as enFormat } from "./messages/en/format";
import { en } from "./messages/en/index";
import { source as enSource } from "./messages/en/source";
import type { sourceTranslation as SourceTranslation } from "./source-catalogs";

interface LocaleCatalogs {
  app: NonNullable<ReturnType<typeof AppTranslation>>;
  source: NonNullable<ReturnType<typeof SourceTranslation>>;
  format: NonNullable<ReturnType<typeof FormatTranslation>>;
}

type LoadableLocale = Exclude<TranslatedLocale, "en">;

const loaders: Record<LoadableLocale, () => Promise<LocaleCatalogs>> = {
  ru: () =>
    Promise.all([import("./messages/ru/index"), import("./messages/ru/source"), import("./messages/ru/format")]).then(
      ([app, source, format]) => ({ app: app.ru, source: source.source, format: format.messages }),
    ),
  tr: () =>
    Promise.all([import("./messages/tr/index"), import("./messages/tr/source"), import("./messages/tr/format")]).then(
      ([app, source, format]) => ({ app: app.tr, source: source.source, format: format.messages }),
    ),
};

const loaded = new Map<TranslatedLocale, LocaleCatalogs>([["en", { app: en, source: enSource, format: enFormat }]]);
const loading = new Map<LoadableLocale, Promise<void>>();

export const appTranslation: typeof AppTranslation = (locale) => loaded.get(locale)?.app;
export const sourceTranslation: typeof SourceTranslation = (locale) => loaded.get(locale)?.source;
export const formatTranslation: typeof FormatTranslation = (locale) => loaded.get(locale)?.format;
export const localeLoaded: typeof LocaleLoaded = (locale) => loaded.has(locale);

export const loadLocale: typeof LoadLocale = (locale) => {
  if (locale === "en" || loaded.has(locale)) return Promise.resolve();
  const pending = loading.get(locale);
  if (pending) return pending;
  const next = loaders[locale]().then(
    (catalogs) => {
      loaded.set(locale, catalogs);
      loading.delete(locale);
    },
    (error: unknown) => {
      loading.delete(locale);
      throw error;
    },
  );
  loading.set(locale, next);
  return next;
};
