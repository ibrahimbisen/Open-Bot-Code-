import { canAdministerServer, machineLoadReading } from "@codebot/contracts/ipc";
import { MACHINE_LOAD_CAPABILITY, MACHINE_LOAD_ROUTES } from "@codebot/contracts/team-protocol/machine-load-v1";
import { sourceText } from "@codebot/i18n/source";
import { runCauseEffect } from "../../backend/effect-boundary";
import type { HostBorrowService } from "../host-borrow-service";
import type { TeamApiMachine } from "./dependencies";
import { HttpError } from "./http-error";
import type { RouteOutcome, TeamApiRequestContext } from "./request-context";
import { readJson } from "./request-helpers";

export type TeamApiMachineLoadSharing = Pick<HostBorrowService, "isBorrowableFor">;

export async function routeMachineLoad(
  context: TeamApiRequestContext,
  machine: Pick<TeamApiMachine, "metrics"> | undefined,
  sharing: TeamApiMachineLoadSharing | undefined,
): Promise<RouteOutcome> {
  const { method, url, capabilities, member, request, json } = context;
  if (method !== "POST" || url.pathname !== MACHINE_LOAD_ROUTES.load) return "unmatched";
  if (!machine || !sharing || !capabilities.has(MACHINE_LOAD_CAPABILITY))
    throw new HttpError(400, sourceText("error.team.machineResourcesUnsupported"));
  if (!canAdministerServer(member.role) && !sharing.isBorrowableFor(member.id))
    throw new HttpError(403, sourceText("error.host.borrowLoadNotShared"));
  await readJson(request);
  return json(200, machineLoadReading(await runCauseEffect(machine.metrics())));
}
