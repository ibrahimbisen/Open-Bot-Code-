import type { DynamicToolResult } from "../protocol";
import { codeBotToolFailure } from "./routine-tools";

/**
 * Who may use the Velm tools (src/backend/agent/velm-tools.ts). The boards are this computer's, so the rules are the
 * CRM's: not for a team member's message, not for an agent that team members can see, and not in an external chat or a
 * channel. The Rust tool router answers with the same texts (`crates/runtime/src/tools/net/velm.rs`; a test compares).
 */
export const VELM_REFUSALS = {
  fromRemoteMember: "A team member's message cannot use Velm boards. Ask the member to open the board in Velm.",
  visibleToMembers:
    "Team members can see this agent, so it cannot read or change Velm boards. Ask an owner or admin to set this agent to No access for Everyone and for each role, in the server's Roles settings.",
  externalOrChannel: "Velm boards do not work in an external chat or a channel. Use them in your own CodeBot chat.",
} as const;

/** The checks of one call, asked in this order; each is asked only when the ones before it passed. */
export interface VelmToolCaller {
  /** The turn answers a team member's message. */
  fromRemoteMember(): boolean;
  /** Team members can see the calling agent. */
  visibleToMembers(): boolean;
  /** The calling thread is an external chat (messaging link) or a channel. */
  externalOrChannel(): boolean;
}

/** The failure for a caller that may not use the Velm tools, or null. */
export function velmToolRefusal(caller: VelmToolCaller): DynamicToolResult | null {
  if (caller.fromRemoteMember()) return codeBotToolFailure(VELM_REFUSALS.fromRemoteMember);
  if (caller.visibleToMembers()) return codeBotToolFailure(VELM_REFUSALS.visibleToMembers);
  if (caller.externalOrChannel()) return codeBotToolFailure(VELM_REFUSALS.externalOrChannel);
  return null;
}
