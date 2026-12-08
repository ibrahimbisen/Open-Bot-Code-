import type { WorkingStyleSettings } from "@codebot/contracts/ipc";
import { WORKING_STYLE_CAPABILITY, WORKING_STYLE_ROUTES } from "@codebot/contracts/team-protocol/working-style-v1";
import { sourceText } from "@codebot/i18n/source";
import { runCauseEffect } from "../../backend/effect-boundary";
import { parseWorkingStyleSettings, type WorkingStylePreferenceStore } from "../working-style-preference-store";
import { HttpError } from "./http-error";
import type { RouteOutcome, TeamApiRequestContext } from "./request-context";
import { readJson, requireAdmin } from "./request-helpers";

export type TeamApiWorkingStyle = Pick<WorkingStylePreferenceStore, "get" | "set">;

export async function routeWorkingStyle(
  context: TeamApiRequestContext,
  workingStyle: TeamApiWorkingStyle | undefined,
): Promise<RouteOutcome> {
  const { method, url, capabilities, member, request, json } = context;
  if (
    method !== "POST" ||
    (url.pathname !== WORKING_STYLE_ROUTES.settings && url.pathname !== WORKING_STYLE_ROUTES.update)
  )
    return "unmatched";
  if (!workingStyle || !capabilities.has(WORKING_STYLE_CAPABILITY))
    throw new HttpError(400, sourceText("error.project.workingStyleUnsupported"));
  const body = await readJson(request);
  if (url.pathname === WORKING_STYLE_ROUTES.settings) return json(200, workingStyle.get());
  requireAdmin(member);
  let settings: WorkingStyleSettings;
  try {
    settings = parseWorkingStyleSettings(body);
  } catch {
    throw new HttpError(400, sourceText("error.project.workingStyleInvalid"));
  }
  return json(200, await runCauseEffect(workingStyle.set(settings)));
}
