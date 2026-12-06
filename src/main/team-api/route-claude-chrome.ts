import { CLAUDE_CHROME_CAPABILITY, CLAUDE_CHROME_ROUTES } from "@codebot/contracts/team-protocol/claude-chrome-v1";
import { sourceText } from "@codebot/i18n/source";
import { runCauseEffect } from "../../backend/effect-boundary";
import type { TeamApiAdmin } from "./dependencies";
import { HttpError } from "./http-error";
import type { RouteOutcome, TeamApiRequestContext } from "./request-context";
import { readJson, requireAdmin } from "./request-helpers";

export async function routeClaudeChrome(
  context: TeamApiRequestContext,
  admin: TeamApiAdmin | undefined,
): Promise<RouteOutcome> {
  const { method, url, capabilities, member, request, json } = context;
  if (
    method !== "POST" ||
    (url.pathname !== CLAUDE_CHROME_ROUTES.settings && url.pathname !== CLAUDE_CHROME_ROUTES.update)
  )
    return "unmatched";
  const setting = admin?.claudeChrome;
  if (!setting || !capabilities.has(CLAUDE_CHROME_CAPABILITY))
    throw new HttpError(400, sourceText("error.team.claudeChromeUnsupported"));
  requireAdmin(member);
  const body = await readJson(request);
  if (url.pathname === CLAUDE_CHROME_ROUTES.settings) return json(200, setting.get());
  return json(200, await runCauseEffect(setting.set(body.enabled === true)));
}
