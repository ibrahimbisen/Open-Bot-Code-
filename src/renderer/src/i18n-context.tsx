import { type AppLanguage, DEFAULT_APP_LANGUAGE } from "@codebot/contracts/app-language";
import type { HourCycle } from "@codebot/contracts/ipc";
import {
  type AppTranslate,
  formatLocale,
  localeDirection,
  resolveLocale,
  type TranslatedLocale,
  translateFor,
} from "@codebot/i18n";
import { TextProvider } from "@codebot/ui/text";
import type { JSX } from "@solidjs/web";
import {
  createContext,
  createEffect,
  createMemo,
  createSignal,
  onSettled,
  type ParentProps,
  Show,
  useContext,
} from "solid-js";
import { appPort } from "./app-port";

export interface I18nValue {
  language: () => AppLanguage;
  locale: () => TranslatedLocale;
  t: AppTranslate;
  hourCycle: () => HourCycle | undefined;
  ready: () => boolean;
}

function createI18nValue(): I18nValue {
  const [language, setLanguage] = createSignal<AppLanguage>(DEFAULT_APP_LANGUAGE);
  const [hourCycle, setHourCycle] = createSignal<HourCycle | undefined>(undefined);
  const [hourCycleRead, setHourCycleRead] = createSignal(false);
  const [preferenceRead, setPreferenceRead] = createSignal(false);
  const locale = createMemo(() => resolveLocale(language(), navigator.language));
  const translate = createMemo(() => translateFor(locale()));
  const t: AppTranslate = (key, ...params) => translate()(key, ...params);

  createEffect(
    () => locale(),
    (value) => {
      document.documentElement.lang = value;
      document.documentElement.dir = localeDirection(value);
    },
  );

  function confirm(next: AppLanguage): void {
    setLanguage(next);
    setPreferenceRead(true);
  }

  onSettled(() => {
    void appPort()
      .getAppLanguagePreference()
      .then((preference) => {
        confirm(preference.language);
      })
      .catch(() => setPreferenceRead(true));
    void appPort()
      .getAppInfo()
      .then((info) => setHourCycle(info.hourCycle))
      .catch(() => undefined)
      .finally(() => setHourCycleRead(true));
    return appPort().onAppLanguagePreference((preference) => confirm(preference.language));
  });

  return {
    language,
    locale,
    t,
    hourCycle,
    ready: () => preferenceRead() && hourCycleRead(),
  };
}

const FALLBACK: I18nValue = {
  language: () => DEFAULT_APP_LANGUAGE,
  locale: () => resolveLocale(DEFAULT_APP_LANGUAGE, navigator.language),
  t: translateFor(resolveLocale(DEFAULT_APP_LANGUAGE, navigator.language)),
  hourCycle: () => undefined,
  ready: () => true,
};

const I18nContext = createContext<I18nValue>(FALLBACK, { name: "I18n" });

export function I18nProvider(props: ParentProps<{ waitForLanguage?: boolean }>): JSX.Element {
  const value = createI18nValue();
  const started = createMemo<boolean>((was) => was === true || !props.waitForLanguage || value.ready());
  return (
    <I18nContext value={value}>
      <TextProvider
        locale={value.locale()}
        formatLocale={formatLocale(value.language(), navigator.language, value.hourCycle())}
      >
        <Show when={started()}>{props.children}</Show>
      </TextProvider>
    </I18nContext>
  );
}

export function StaticI18nProvider(
  props: ParentProps<{ locale: TranslatedLocale; formatLocale?: string }>,
): JSX.Element {
  const locale = () => props.locale;
  const value: I18nValue = {
    language: () => props.locale,
    locale,
    t: (key, ...params) => translateFor(locale())(key, ...params),
    hourCycle: () => undefined,
    ready: () => true,
  };
  createEffect(locale, (shown) => {
    const previous = document.documentElement.lang;
    const previousDirection = document.documentElement.dir;
    document.documentElement.lang = shown;
    document.documentElement.dir = localeDirection(shown);
    return () => {
      document.documentElement.lang = previous;
      document.documentElement.dir = previousDirection;
    };
  });
  return (
    <I18nContext value={value}>
      <TextProvider locale={locale()} formatLocale={props.formatLocale}>
        {props.children}
      </TextProvider>
    </I18nContext>
  );
}

export function useI18n(): I18nValue {
  return useContext(I18nContext);
}
