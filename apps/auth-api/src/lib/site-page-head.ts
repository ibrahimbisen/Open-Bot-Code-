import { SITE_OPEN_GRAPH_LOCALE } from "./site-locale";
import { CODEBOT_X_HANDLE, type PageSocialImage, pageSocialImageMeta } from "./site-metadata";

export interface SitePageHead {
  path: string;
  title: string;
  description: string;
  image: PageSocialImage;
}

export function sitePageHead(siteUrl: string, head: SitePageHead) {
  const url = new URL(head.path, siteUrl).toString();
  const image = pageSocialImageMeta(head.image, siteUrl);
  return {
    meta: [
      { title: head.title },
      { name: "description", content: head.description },
      { property: "og:type", content: "website" },
      { property: "og:site_name", content: "CodeBot" },
      { property: "og:locale", content: SITE_OPEN_GRAPH_LOCALE },
      { property: "og:url", content: url },
      { property: "og:title", content: head.title },
      { property: "og:description", content: head.description },
      ...image.openGraph,
      { name: "twitter:card", content: "summary_large_image" },
      { name: "twitter:site", content: CODEBOT_X_HANDLE },
      { name: "twitter:title", content: head.title },
      { name: "twitter:description", content: head.description },
      ...image.twitter,
    ],
    links: [{ rel: "canonical", href: url }],
  };
}
