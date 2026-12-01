// @vitest-environment node

import type { ConversationSubagent } from "@codebot/contracts/ipc";
import { describe, expect, it } from "vitest";
import { countRunningSubagents, runningSubagentCounts, type SubagentList } from "./running-subagents";

function subagent(id: string, status: ConversationSubagent["status"]): ConversationSubagent {
  return {
    id,
    title: id,
    agentType: null,
    prompt: null,
    status,
    startedAt: "2026-12-01T00:00:00.000Z",
    endedAt: status === "running" ? null : "2026-12-01T00:01:00.000Z",
    steps: [],
    error: null,
    background: true,
  };
}

describe("countRunningSubagents", () => {
  it("counts running subagents across the main chat and side threads, once each", () => {
    const main = [subagent("a", "running"), subagent("b", "completed"), subagent("c", "running")];
    const thread = [subagent("d", "running"), subagent("e", "failed"), subagent("a", "running")];
    expect(countRunningSubagents([main, undefined, thread])).toBe(3);
  });

  it("is zero when nothing runs", () => {
    expect(countRunningSubagents([[subagent("a", "stopped")], []])).toBe(0);
  });
});

describe("runningSubagentCounts", () => {
  const lists: Record<string, SubagentList[]> = {
    busy: [[subagent("a", "running"), subagent("b", "running")]],
    stale: [[subagent("c", "running")]],
  };

  it("counts only agents the runtime reports, and keeps an unloaded one at zero", () => {
    const counts = runningSubagentCounts({
      agentIds: ["busy", "stale", "unloaded", "idle"],
      subagentTurns: { busy: "turn-1", unloaded: "turn-2", gone: "turn-3" },
      lists: (agentId) => lists[agentId] ?? [],
    });
    expect(counts).toEqual({ busy: 2, unloaded: 0 });
  });
});
