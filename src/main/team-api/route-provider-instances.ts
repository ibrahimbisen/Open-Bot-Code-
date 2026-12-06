import { parseProviderInstanceRef, parseProviderInstanceUpdate } from "@codebot/contracts/ipc";
import {
  PROVIDER_INSTANCES_CAPABILITY,
  PROVIDER_INSTANCES_ROUTES,
} from "@codebot/contracts/team-protocol/provider-instances-v1";
import { sourceText } from "@codebot/i18n/source";
import { runCauseEffect } from "../../backend/effect-boundary";
import { ProviderInstanceRefused } from "../provider-instance-store";
import type { TeamApiAdmin } from "./dependencies";
import { HttpError } from "./http-error";
import type { RouteOutcome, TeamApiRequestContext } from "./request-context";
import { readJson, requireAdmin } from "./request-helpers";

export async function routeProviderInstances(
  context: TeamApiRequestContext,
  admin: TeamApiAdmin | undefined,
): Promise<RouteOutcome> {
  const { method, url, capabilities, member, request, json } = context;
  if (
    method !== "POST" ||
    (url.pathname !== PROVIDER_INSTANCES_ROUTES.settings && url.pathname !== PROVIDER_INSTANCES_ROUTES.update)
  )
    return "unmatched";
  const instances = admin?.providerInstances;
  if (!instances || !capabilities.has(PROVIDER_INSTANCES_CAPABILITY))
    throw new HttpError(400, sourceText("error.team.providerInstancesUnsupported"));
  requireAdmin(member);
  const body = await readJson(request);
  try {
    if (url.pathname === PROVIDER_INSTANCES_ROUTES.settings)
      return json(200, instances.get(parsed(parseProviderInstanceRef, body)));
    return json(200, await runCauseEffect(instances.set(parsed(parseProviderInstanceUpdate, body))));
  } catch (error) {
    if (error instanceof ProviderInstanceRefused) throw new HttpError(400, error.message);
    throw error;
  }
}

function parsed<T>(parse: (value: unknown) => T, body: unknown): T {
  try {
    return parse(body);
  } catch {
    throw new HttpError(400, "Invalid provider instance.");
  }
}
