import { decodeHostBrowserTabLimit } from "@codebot/contracts/ipc";
import {
  BROWSER_TAB_LIMIT_CAPABILITY,
  BROWSER_TAB_LIMIT_ROUTES,
} from "@codebot/contracts/team-protocol/browser-tab-limit-v1";
import { sourceText } from "@codebot/i18n/source";
import { runCauseEffect } from "../../backend/effect-boundary";
import type { TeamApiAdmin } from "./dependencies";
import { HttpError } from "./http-error";
import type { RouteOutcome, TeamApiRequestContext } from "./request-context";
import { readJson, requireAdmin } from "./request-helpers";

export async function routeBrowserTabLimit(
  context: TeamApiRequestContext,
  admin: TeamApiAdmin | undefined,
): Promise<RouteOutcome> {
  const { method, url, capabilities, member, request, json } = context;
  if (
    method !== "POST" ||
    (url.pathname !== BROWSER_TAB_LIMIT_ROUTES.settings && url.pathname !== BROWSER_TAB_LIMIT_ROUTES.update)
  )
    return "unmatched";
  const setting = admin?.browserTabLimit;
  if (!setting || !capabilities.has(BROWSER_TAB_LIMIT_CAPABILITY))
    throw new HttpError(400, sourceText("error.advanced.browserTabLimitUnsupported"));
  const body = await readJson(request);
  if (url.pathname === BROWSER_TAB_LIMIT_ROUTES.settings) return json(200, setting.get());
  requireAdmin(member);
  let limit: number;
  try {
    limit = decodeHostBrowserTabLimit(body).limit;
  } catch {
    throw new HttpError(400, sourceText("error.advanced.invalidTabLimit"));
  }
  return json(200, await runCauseEffect(setting.set(limit)));
}
