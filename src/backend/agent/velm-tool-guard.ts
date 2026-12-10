import type { DynamicToolResult } from "../protocol";
import { codeBotToolFailure } from "./routine-tools";

export const VELM_REFUSALS = {
  fromRemoteMember: "A team member's message cannot use Velm boards. Ask the member to open the board in Velm.",
  visibleToMembers:
    "Team members can see this agent, so it cannot read or change Velm boards. Ask an owner or admin to set this agent to No access for Everyone and for each role, in the server's Roles settings.",
  externalOrChannel: "Velm boards do not work in an external chat or a channel. Use them in your own CodeBot chat.",
} as const;

export interface VelmToolCaller {
  fromRemoteMember(): boolean;
  visibleToMembers(): boolean;
  externalOrChannel(): boolean;
}

export function velmToolRefusal(caller: VelmToolCaller): DynamicToolResult | null {
  if (caller.fromRemoteMember()) return codeBotToolFailure(VELM_REFUSALS.fromRemoteMember);
  if (caller.visibleToMembers()) return codeBotToolFailure(VELM_REFUSALS.visibleToMembers);
  if (caller.externalOrChannel()) return codeBotToolFailure(VELM_REFUSALS.externalOrChannel);
  return null;
}
