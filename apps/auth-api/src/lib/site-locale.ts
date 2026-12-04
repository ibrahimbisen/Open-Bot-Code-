import type { AppTranslate } from "@codebot/i18n";
import { loadPageText } from "./page-text";
import { type SiteChrome, siteText } from "./site-text";

export const SITE_OPEN_GRAPH_LOCALE = "en_US";

export async function loadSiteChrome(): Promise<SiteChrome> {
  const { lang, dir, text } = await loadPageText(siteText);
  return { lang, dir, text };
}

export async function loadSitePage<Text>(build: (t: AppTranslate) => Text) {
  const [page, site] = await Promise.all([loadPageText(build), loadSiteChrome()]);
  return { ...page, site };
}
