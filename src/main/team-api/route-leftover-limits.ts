import { parseAddLeftoverJob, parseLeftoverJobInput, parseLeftoverSettings } from "@codebot/contracts/ipc";
import {
  LEFTOVER_LIMITS_CAPABILITY,
  LEFTOVER_LIMITS_ROUTES,
} from "@codebot/contracts/team-protocol/leftover-limits-v1";
import { sourceText } from "@codebot/i18n/source";
import type { Effect } from "effect";
import { runCauseEffect } from "../../backend/effect-boundary";
import { LeftoverRefusal } from "../leftover-limits/leftover-service";
import type { TeamApiLeftover } from "./dependencies";
import { HttpError } from "./http-error";
import type { RouteOutcome, TeamApiRequestContext } from "./request-context";
import { readJson } from "./request-helpers";

const ROUTES: ReadonlySet<string> = new Set(Object.values(LEFTOVER_LIMITS_ROUTES));

function parsed<A>(parse: (value: unknown) => A, value: unknown): A {
  try {
    return parse(value);
  } catch (error) {
    throw new HttpError(400, error instanceof Error ? error.message : sourceText("error.team.leftoverUnsupported"));
  }
}

export async function routeLeftoverLimits(
  context: TeamApiRequestContext,
  leftover: TeamApiLeftover | undefined,
): Promise<RouteOutcome> {
  const { method, url, capabilities, member, request, json } = context;
  if (method !== "POST" || !ROUTES.has(url.pathname)) return "unmatched";
  if (!leftover || !capabilities.has(LEFTOVER_LIMITS_CAPABILITY))
    throw new HttpError(400, sourceText("error.team.leftoverUnsupported"));
  const body = await readJson(request);
  const viewer = leftover.viewer(member);
  const { service } = leftover;
  switch (url.pathname) {
    case LEFTOVER_LIMITS_ROUTES.overview:
      return json(200, await runCauseEffect(service.overview(viewer)));
    case LEFTOVER_LIMITS_ROUTES.settings:
      return json(200, await refusals(service.saveSettings(viewer, parsed(parseLeftoverSettings, body))));
    case LEFTOVER_LIMITS_ROUTES.addJob:
      return json(200, await refusals(service.addJob(viewer, parsed(parseAddLeftoverJob, body))));
    case LEFTOVER_LIMITS_ROUTES.removeJob:
      return json(200, await refusals(service.removeJob(viewer, parsed(parseLeftoverJobInput, body).jobId)));
    case LEFTOVER_LIMITS_ROUTES.startJob:
      return json(200, await refusals(service.startJob(viewer, parsed(parseLeftoverJobInput, body).jobId)));
    default:
      return "unmatched";
  }
}

async function refusals<A>(operation: Effect.Effect<A, { readonly cause: unknown }>): Promise<A> {
  try {
    return await runCauseEffect(operation);
  } catch (error) {
    if (error instanceof LeftoverRefusal) throw new HttpError(409, error.message);
    throw error;
  }
}
