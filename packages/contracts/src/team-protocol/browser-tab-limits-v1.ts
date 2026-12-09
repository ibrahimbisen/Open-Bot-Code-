import { adminRoute, boolean, count, empty, fields, type OptionalRouteCodec } from "./admin-wire";

export const BROWSER_TAB_LIMITS_CAPABILITY = "browser-tab-limits-v1";

export const BROWSER_TAB_LIMITS_ROUTES = {
  settings: "/v1/admin/host/browser-tab-limits",
  update: "/v1/admin/host/browser-tab-limits/update",
} as const;

const limits = fields({ tabsPerAgent: count, closeIdleTabs: boolean });

export const BROWSER_TAB_LIMITS_CODECS: ReadonlyMap<string, OptionalRouteCodec> = new Map([
  [BROWSER_TAB_LIMITS_ROUTES.settings, adminRoute(empty, limits)],
  [BROWSER_TAB_LIMITS_ROUTES.update, adminRoute(limits, limits)],
]);
