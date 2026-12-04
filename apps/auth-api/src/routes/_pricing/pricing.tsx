import { createFileRoute } from "@tanstack/solid-router";
import { pricingPageText } from "../../components/pricing/pricing-page-text";
import { loadPageText } from "../../lib/page-text";
import { PRICING_ROUTE, PRICING_SOCIAL_IMAGE_PATH } from "../../lib/pricing-page";
import { loadSiteChrome } from "../../lib/site-locale";
import { sitePageHead } from "../../lib/site-page-head";

export const Route = createFileRoute("/_pricing/pricing")({
  loader: async () => {
    const [page, site] = await Promise.all([loadPageText(pricingPageText), loadSiteChrome()]);
    return { ...page, site };
  },
  head: ({ match, loaderData }) => {
    if (!loaderData)
      return { links: [{ rel: "canonical", href: new URL(PRICING_ROUTE, match.context.siteUrl).toString() }] };
    return sitePageHead(match.context.siteUrl, {
      path: PRICING_ROUTE,
      title: loaderData.text.title,
      description: loaderData.text.description,
      image: { path: PRICING_SOCIAL_IMAGE_PATH, alt: loaderData.text.imageAlt },
    });
  },
});
