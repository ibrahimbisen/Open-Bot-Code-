import type { AppTranslate, TranslatedLocale } from "@codebot/i18n";

export interface PageText<Text> {
  lang: string;
  dir: "ltr";
  locale: TranslatedLocale;
  text: Text;
}

export async function loadPageText<Text>(build: (t: AppTranslate) => Text): Promise<PageText<Text>> {
  const { translateFor } = await import("@codebot/i18n");
  return { lang: "en", dir: "ltr", locale: "en", text: build(translateFor("en")) };
}
