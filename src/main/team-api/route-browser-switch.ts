import { decodeHostBrowserSwitch } from "@codebot/contracts/ipc";
import { BROWSER_SWITCH_CAPABILITY, BROWSER_SWITCH_ROUTES } from "@codebot/contracts/team-protocol/browser-switch-v1";
import { sourceText } from "@codebot/i18n/source";
import { runCauseEffect } from "../../backend/effect-boundary";
import type { TeamApiAdmin } from "./dependencies";
import { HttpError } from "./http-error";
import type { RouteOutcome, TeamApiRequestContext } from "./request-context";
import { readJson, requireAdmin } from "./request-helpers";

export async function routeBrowserSwitch(
  context: TeamApiRequestContext,
  admin: TeamApiAdmin | undefined,
): Promise<RouteOutcome> {
  const { method, url, capabilities, member, request, json } = context;
  if (
    method !== "POST" ||
    (url.pathname !== BROWSER_SWITCH_ROUTES.settings && url.pathname !== BROWSER_SWITCH_ROUTES.update)
  )
    return "unmatched";
  const setting = admin?.browserSwitch;
  if (!setting || !capabilities.has(BROWSER_SWITCH_CAPABILITY))
    throw new HttpError(400, sourceText("error.advanced.browserUnsupported"));
  const body = await readJson(request);
  if (url.pathname === BROWSER_SWITCH_ROUTES.settings) return json(200, setting.get());
  requireAdmin(member);
  let enabled: boolean;
  try {
    enabled = decodeHostBrowserSwitch(body).enabled;
  } catch {
    throw new HttpError(400, sourceText("error.advanced.invalidChange"));
  }
  return json(200, await runCauseEffect(setting.set(enabled)));
}
