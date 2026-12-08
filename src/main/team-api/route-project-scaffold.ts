import { decodeProjectScaffoldSetting, type ProjectScaffoldSetting } from "@codebot/contracts/ipc";
import {
  PROJECT_SCAFFOLD_CAPABILITY,
  PROJECT_SCAFFOLD_ROUTES,
} from "@codebot/contracts/team-protocol/project-scaffold-v1";
import { sourceText } from "@codebot/i18n/source";
import { runCauseEffect } from "../../backend/effect-boundary";
import { checkTemplateFolder } from "../../backend/projects/project-scaffold";
import type { TeamApiAdmin } from "./dependencies";
import { HttpError } from "./http-error";
import type { RouteOutcome, TeamApiRequestContext } from "./request-context";
import { readJson, requireAdmin, requireOwner } from "./request-helpers";

export async function routeProjectScaffold(
  context: TeamApiRequestContext,
  admin: TeamApiAdmin | undefined,
): Promise<RouteOutcome> {
  const { method, url, capabilities, member, request, json } = context;
  if (
    method !== "POST" ||
    (url.pathname !== PROJECT_SCAFFOLD_ROUTES.settings && url.pathname !== PROJECT_SCAFFOLD_ROUTES.update)
  )
    return "unmatched";
  const setting = admin?.projectScaffold;
  if (!setting || !capabilities.has(PROJECT_SCAFFOLD_CAPABILITY))
    throw new HttpError(400, sourceText("error.team.projectScaffoldUnsupported"));
  requireAdmin(member);
  const body = await readJson(request);
  if (url.pathname === PROJECT_SCAFFOLD_ROUTES.settings) return json(200, setting.get());
  const wanted = requestedSetting(body);
  if (wanted.templateFolder !== setting.get().templateFolder) {
    requireOwner(member);
    await checkTemplateFolder(wanted.templateFolder).catch(() => {
      throw new HttpError(400, sourceText("error.team.projectTemplateFolderInvalid"));
    });
  }
  return json(200, await runCauseEffect(setting.set(wanted)));
}

function requestedSetting(body: unknown): ProjectScaffoldSetting {
  try {
    return decodeProjectScaffoldSetting(body);
  } catch {
    throw new HttpError(400, "A project file setting is required.");
  }
}
