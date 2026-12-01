import type { ConversationSubagent } from "@codebot/contracts/ipc";

export type SubagentList = readonly ConversationSubagent[] | undefined;

/** Running subagents in one agent's chats. A subagent listed twice counts once. */
export function countRunningSubagents(lists: Iterable<SubagentList>): number {
  const running = new Set<string>();
  for (const list of lists) {
    for (const subagent of list ?? []) if (subagent.status === "running") running.add(subagent.id);
  }
  return running.size;
}

export interface RunningSubagentsInput {
  agentIds: readonly string[];
  /** The runtime snapshot's agents with running subagents. Only these are counted. */
  subagentTurns: Record<string, string>;
  /** The subagent cards this window holds for an agent: its main chat and its side threads. */
  lists: (agentId: string) => Iterable<SubagentList>;
}

/**
 * Agent id to its running subagent count. An agent is present only while the runtime reports
 * running subagents; `0` means they run but this window has not loaded their cards.
 */
export function runningSubagentCounts(input: RunningSubagentsInput): Record<string, number> {
  const counts: Record<string, number> = {};
  for (const agentId of input.agentIds) {
    if (input.subagentTurns[agentId]) counts[agentId] = countRunningSubagents(input.lists(agentId));
  }
  return counts;
}
