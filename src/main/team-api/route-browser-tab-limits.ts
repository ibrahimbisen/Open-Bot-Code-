import { type BrowserTabLimits, decodeBrowserTabLimits } from "@codebot/contracts/ipc";
import {
  BROWSER_TAB_LIMITS_CAPABILITY,
  BROWSER_TAB_LIMITS_ROUTES,
} from "@codebot/contracts/team-protocol/browser-tab-limits-v1";
import { sourceText } from "@codebot/i18n/source";
import { runCauseEffect } from "../../backend/effect-boundary";
import type { TeamApiAdmin } from "./dependencies";
import { HttpError } from "./http-error";
import type { RouteOutcome, TeamApiRequestContext } from "./request-context";
import { readJson, requireAdmin } from "./request-helpers";

export async function routeBrowserTabLimits(
  context: TeamApiRequestContext,
  admin: TeamApiAdmin | undefined,
): Promise<RouteOutcome> {
  const { method, url, capabilities, member, request, json } = context;
  if (
    method !== "POST" ||
    (url.pathname !== BROWSER_TAB_LIMITS_ROUTES.settings && url.pathname !== BROWSER_TAB_LIMITS_ROUTES.update)
  )
    return "unmatched";
  const setting = admin?.browserTabLimits;
  if (!setting || !capabilities.has(BROWSER_TAB_LIMITS_CAPABILITY))
    throw new HttpError(400, sourceText("error.team.browserTabLimitsUnsupported"));
  requireAdmin(member);
  const body = await readJson(request);
  if (url.pathname === BROWSER_TAB_LIMITS_ROUTES.settings) return json(200, setting.get());
  return json(200, await runCauseEffect(setting.set(requestedLimits(body))));
}

function requestedLimits(body: unknown): BrowserTabLimits {
  try {
    return decodeBrowserTabLimits(body);
  } catch {
    throw new HttpError(400, "Browser tab limits are required.");
  }
}
