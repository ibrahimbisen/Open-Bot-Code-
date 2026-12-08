import type { landingPageText } from "./landing-page-text";
import { type loadSitePage, SITE_OPEN_GRAPH_LOCALE } from "./site-locale";
import { CODEBOT_SITE_URL, codeBotHomeHead, type HomePageHead } from "./site-metadata";
import { CODEBOT_SOFTWARE_APPLICATION } from "./software-application";

type LandingPageData = Awaited<ReturnType<typeof loadSitePage<ReturnType<typeof landingPageText>>>>;

export function landingHead(siteUrl: string, data: LandingPageData | undefined) {
  if (!data) return { links: [{ rel: "canonical", href: new URL("/", CODEBOT_SITE_URL).toString() }] };
  const head: HomePageHead = {
    title: data.text.title,
    description: data.text.description,
    questions: data.text.faq.questions,
    path: "/",
    openGraphLocale: SITE_OPEN_GRAPH_LOCALE,
  };
  return codeBotHomeHead(CODEBOT_SOFTWARE_APPLICATION, siteUrl, head);
}
