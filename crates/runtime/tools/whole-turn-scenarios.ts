// biome-ignore-all lint: fixture recorder scenarios, run by hand with bun through record-whole-turn.ts.
// The scenarios of record-whole-turn.ts beyond the first eight: every branch of the turn loop that the Rust port has,
// each driven through the real TypeScript TurnLifecycle.

export function addScenarios(h: any) {
  const { add, config, delivery, userMessage, baseSnapshot, queue, fail, N, T, started, completed, itemStarted, itemCompleted, delta, errorEvent, message, command } = h;
  const tool = (id: string, status = "completed") => command(id, "npm test", status);
  const steps = (cfg: any, turn: string) => [
    { n: itemStarted(cfg, turn, tool("cmd1", "inProgress")), dt: 5 },
    { n: itemCompleted(cfg, turn, tool("cmd1")), dt: 50 },
  ];
  const resetsAt = 1767240000;

  // ------------------------------------------------------------ usage limits
  {
    const cfg = config();
    add("usage-limit-requeue", cfg, [
      { n: started(cfg, "t1") },
      { n: N("codebot/usageLimit", { threadId: T(cfg), turnId: "t1", resetsAt }), dt: 10 },
      { n: errorEvent(cfg, "t1", "You've hit your usage limit.", { codexErrorInfo: "usageLimitExceeded" }), dt: 5 },
      { n: completed(cfg, "t1", "failed"), dt: 5 },
    ]);
  }
  {
    const cfg = config({ returns: { "handoffToolSteps.readCapturedSteps": { t1: "$ npm test\nok" } } });
    add("usage-limit-after-work", cfg, [
      { n: started(cfg, "t1") },
      ...steps(cfg, "t1"),
      { n: N("codebot/usageLimit", { threadId: T(cfg), turnId: "t1", resetsAt: 1767240000.5 }), dt: 10 },
      { n: errorEvent(cfg, "t1", "You've hit your usage limit.", { codexErrorInfo: "usageLimitExceeded" }), dt: 5 },
      { n: completed(cfg, "t1", "failed"), dt: 5 },
    ]);
  }
  {
    const cfg = config({ returns: { "handoffToolSteps.readCapturedSteps": fail("no history") } });
    add("usage-limit-after-work-no-steps", cfg, [
      { n: started(cfg, "t1") },
      ...steps(cfg, "t1"),
      { n: N("codebot/usageLimit", { threadId: T(cfg), turnId: "t1", resetsAt: null }), dt: 10 },
      { n: completed(cfg, "t1", "failed"), dt: 5 },
    ]);
  }
  {
    // the limit hits a channel turn: the channel delivery goes back to its channel
    const cfg = config({ channel: "ch1", execution: true });
    add("usage-limit-channel", cfg, [
      { n: started(cfg, "t1") },
      { n: N("codebot/usageLimit", { threadId: T(cfg), turnId: "t1", resetsAt }), dt: 10 },
      { n: completed(cfg, "t1", "failed"), dt: 5 },
    ]);
  }

  // ------------------------------------------------------------ provider failures held for a backup
  {
    const cfg = config({ returns: { "hooks.mayFailOver": true, "usageLimits.failureKey": "codex:m1" } });
    add("failover-to-backup", cfg, [
      { n: started(cfg, "t1") },
      { n: errorEvent(cfg, "t1", "503 Service Unavailable: the server is overloaded."), dt: 10 },
      { n: completed(cfg, "t1", "failed"), dt: 5 },
    ]);
  }
  {
    const cfg = config({ returns: { "hooks.mayFailOver": true, "usageLimits.failureKey": "codex:m1", "handoffToolSteps.readCapturedSteps": { t1: "ran npm test" } } });
    add("failover-after-work", cfg, [
      { n: started(cfg, "t1") },
      ...steps(cfg, "t1"),
      { n: errorEvent(cfg, "t1", "503 Service Unavailable: the server is overloaded."), dt: 10 },
      { n: completed(cfg, "t1", "failed"), dt: 5 },
    ]);
  }
  {
    // no backup: the held failure is shown
    const cfg = config({ returns: { "usageLimits.failureKey": "codex:m1", "hooks.mayFailOver": queue(true, false) } });
    add("failover-shown", cfg, [
      { n: started(cfg, "t1") },
      { n: errorEvent(cfg, "t1", "503 Service Unavailable: the server is overloaded."), dt: 10 },
      { n: completed(cfg, "t1", "failed"), dt: 5 },
    ]);
  }
  {
    // a teammate request without an answer runs again on the same provider
    const d = delivery("d1", "Report back", { sender: { kind: "agent", agentId: "a2" }, replyToMessageId: "m-x", expectsReply: false, turnId: "t1" });
    const cfg = config({ deliveries: [d], startingDeliveries: [d], provider: "claude", returns: { "usageLimits.failureKey": "claude:m1" } });
    add("empty-answer-runs-again", cfg, [
      { n: started(cfg, "t1") },
      { n: completed(cfg, "t1"), dt: 5 },
    ]);
  }
  {
    // capacity: the provider retries a model at capacity; the turn is stopped and moves to a backup
    const cfg = config({ returns: { "hooks.mayFailOver": true, "usageLimits.failureKey": "codex:m1" } });
    add("capacity-moves-to-backup", cfg, [
      { n: started(cfg, "t1") },
      { n: errorEvent(cfg, "t1", "Selected model is at capacity. Please try a different model.", { codexErrorInfo: "serverOverloaded" }, { willRetry: true }), dt: 10 },
      { n: completed(cfg, "t1", "interrupted"), dt: 5 },
    ]);
  }

  // ------------------------------------------------------------ refused sessions and safety blocks
  {
    const cfg = config({ clients: { c1: { contextWindow: 200000 } } });
    add("refused-session-retried", cfg, [
      { n: started(cfg, "t1") },
      { n: errorEvent(cfg, "t1", "audio input is not supported by this model"), dt: 10 },
      { n: completed(cfg, "t1", "failed"), dt: 5 },
    ]);
  }
  {
    // the retry was already made: the failure is shown
    const cfg = config({ clients: { c1: { contextWindow: 200000 } }, task: "task1" });
    add("refused-session-task", cfg, [
      { n: started(cfg, "t1") },
      ...steps(cfg, "t1"),
      { n: errorEvent(cfg, "t1", "audio input is not supported by this model"), dt: 10 },
      { n: completed(cfg, "t1", "failed"), dt: 5 },
    ]);
  }
  {
    const cfg = config();
    add("safety-block-reverted", cfg, [
      { n: started(cfg, "t1") },
      { n: errorEvent(cfg, "t1", "This request was blocked.", { codexErrorInfo: "cyberPolicy" }), dt: 10 },
      { n: completed(cfg, "t1", "failed"), dt: 5 },
    ]);
  }
  {
    const cfg = config({ returns: { "client.request": fail("revert failed") } });
    add("safety-block-kept", cfg, [
      { n: started(cfg, "t1") },
      { n: errorEvent(cfg, "t1", "This request was blocked.", { codexErrorInfo: "misalignmentPolicyViolation" }), dt: 10 },
      { n: completed(cfg, "t1", "failed"), dt: 5 },
    ]);
  }

  // ------------------------------------------------------------ the finish check and plan continuations
  const checked = (over: any = {}) =>
    config({ hasCheckFinish: true, ...over, returns: { "planContinuation.consider": { kind: "check", continuations: 1, earlierGaps: ["Earlier gap"] }, ...(over.returns ?? {}) } });
  const withReturns = (cfg: any, returns: any) => ({ ...cfg, returns: { ...cfg.returns, ...returns } });
  {
    const cfg = withReturns(checked({ check: { after: 380, result: { verdict: "continue", missing: "The tests were not run." } } }), {
      "planContinuation.afterFinishCheck": { kind: "finishCheck", gap: "The tests were not run.", current: 1, limit: 5 },
    });
    add("finish-check-continues", cfg, [
      { n: started(cfg, "t1") },
      ...steps(cfg, "t1"),
      { n: itemCompleted(cfg, "t1", message("msg1", "Done, I fixed it.")), dt: 10 },
      { n: completed(cfg, "t1"), dt: 5 },
    ]);
  }
  {
    const cfg = checked({ check: { after: 380, result: { verdict: "done", missing: null } } });
    add("finish-check-done", cfg, [
      { n: started(cfg, "t1") },
      ...steps(cfg, "t1"),
      { n: itemCompleted(cfg, "t1", message("msg1", "Done, I fixed it.")), dt: 10 },
      { n: completed(cfg, "t1"), dt: 5 },
    ]);
  }
  {
    // a new message arrives while the check runs: the check is dropped at its next poll
    const cfg = withReturns(checked({ check: { after: 1500, result: { verdict: "continue", missing: "x" } } }), { "mailbox.laneQueuedIds": queue([], [], [], ["d2"]) });
    add("finish-check-aborted", cfg, [
      { n: started(cfg, "t1") },
      ...steps(cfg, "t1"),
      { n: itemCompleted(cfg, "t1", message("msg1", "Done, I fixed it.")), dt: 10 },
      { n: completed(cfg, "t1"), dt: 5 },
    ]);
  }
  {
    const cfg = checked({ check: { after: 100, fail: true } });
    add("finish-check-failed", cfg, [
      { n: started(cfg, "t1") },
      ...steps(cfg, "t1"),
      { n: itemCompleted(cfg, "t1", message("msg1", "Done, I fixed it.")), dt: 10 },
      { n: completed(cfg, "t1"), dt: 5 },
    ]);
  }
  {
    // the first poll already stops the check
    const cfg = withReturns(checked({ check: { after: 100, result: null } }), { "planContinuation.waitsForCheck": false });
    add("finish-check-not-waited", cfg, [
      { n: started(cfg, "t1") },
      ...steps(cfg, "t1"),
      { n: itemCompleted(cfg, "t1", message("msg1", "Done, I fixed it.")), dt: 10 },
      { n: completed(cfg, "t1"), dt: 5 },
    ]);
  }
  {
    const plan = { threadId: "ext-a1", turnId: "t1", explanation: "Fix it", plan: [{ step: "Read the code", status: "completed" }, { step: "Fix the bug", status: "inProgress" }] };
    const cfg = config({ returns: { "planContinuation.consider": { kind: "plan", current: 1, limit: 5 } } });
    add("plan-continues", cfg, [
      { n: started(cfg, "t1") },
      { n: N("turn/plan/updated", plan), dt: 5 },
      ...steps(cfg, "t1"),
      { n: itemCompleted(cfg, "t1", message("msg1", "Next I will fix the bug.")), dt: 10 },
      { n: completed(cfg, "t1"), dt: 5 },
    ]);
  }
  {
    const cfg = config({ returns: { "planContinuation.consider": { kind: "limitReached" } } });
    add("plan-limit-reached", cfg, [
      { n: started(cfg, "t1") },
      { n: N("turn/plan/updated", { threadId: "ext-a1", turnId: "t1", plan: [{ step: "One", status: "pending" }] }), dt: 5 },
      { n: N("turn/plan/updated", { threadId: "ext-a1", turnId: "t1", plan: [] }), dt: 5 },
      ...steps(cfg, "t1"),
      { n: itemCompleted(cfg, "t1", message("msg1", "I will continue.")), dt: 10 },
      { n: completed(cfg, "t1"), dt: 5 },
    ]);
  }
  {
    // the provider exits mid-turn (claude): the turn continues from its plan
    const cfg = config({ provider: "claude", returns: { "planContinuation.afterProviderExit": { kind: "providerExit" } } });
    add("provider-exit-continues", cfg, [
      { n: started(cfg, "t1") },
      ...steps(cfg, "t1"),
      { n: errorEvent(cfg, "t1", "Claude Code process exited with code 1", { code: "EPIPE" }), dt: 10 },
      { n: completed(cfg, "t1", "failed"), dt: 5 },
    ]);
  }

  // ------------------------------------------------------------ turns without an answer
  {
    const cfg = config();
    add("no-answer-fails", cfg, [{ n: started(cfg, "t1") }, { n: completed(cfg, "t1"), dt: 5 }]);
  }
  {
    const cfg = config();
    add("no-answer-after-steps", cfg, [{ n: started(cfg, "t1") }, ...steps(cfg, "t1"), { n: completed(cfg, "t1"), dt: 5 }]);
  }
  {
    // the narration of the turn becomes its answer
    const cfg = config({ provider: "claude" });
    add("narration-becomes-answer", cfg, [
      { n: started(cfg, "t1") },
      { n: itemCompleted(cfg, "t1", message("t1:narration:1", "Here is what I found: all good.", "commentary")), dt: 5 },
      { n: completed(cfg, "t1"), dt: 5 },
    ]);
  }

  // ------------------------------------------------------------ results between teammates
  {
    const d = delivery("d1", "Please check the logs", { sender: { kind: "agent", agentId: "a2" }, expectsReply: true, turnId: "t1" });
    const cfg = config({
      deliveries: [d],
      startingDeliveries: [d],
      agentExists: ["a1", "a2"],
      returns: { "mailbox.chainOriginAgentId": "a2", "mailbox.expectsReply": true, "mailbox.requesterIds": ["a2"], "mailbox.enqueue": { deliveries: [{ id: "r1" }] } },
    });
    add("teammate-result-sent", cfg, [
      { n: started(cfg, "t1") },
      { n: itemCompleted(cfg, "t1", message("msg1", "The logs are clean.")), dt: 10 },
      { n: completed(cfg, "t1"), dt: 5 },
    ]);
  }
  {
    const d = delivery("d1", "Please check the logs", { sender: { kind: "agent", agentId: "a2" }, expectsReply: true, turnId: "t1" });
    const cfg = config({ deliveries: [d], startingDeliveries: [d], agentExists: ["a1", "a2"], returns: { "mailbox.answerFailedRequest": "a2" } });
    add("teammate-request-failed", cfg, [
      { n: started(cfg, "t1") },
      { n: errorEvent(cfg, "t1", "stream disconnected before completion"), dt: 10 },
      { n: completed(cfg, "t1", "failed"), dt: 5 },
    ]);
  }
  {
    // a task that a teammate's request waits for ended: the teammate gets a note
    const d = delivery("d1", "Task done", { sender: { kind: "agent", agentId: "a1" }, turnId: "t1" }, { senderTaskId: "task9" });
    const cfg = config({
      deliveries: [d],
      startingDeliveries: [d],
      agentExists: ["a1", "a3"],
      returns: { "mailbox.requestsHeldByTask": ["req1"], "mailbox.requestSenderAgentId": "a3" },
    });
    add("task-result-relayed", cfg, [
      { n: started(cfg, "t1") },
      { n: itemCompleted(cfg, "t1", message("msg1", "Everything is finished.")), dt: 10 },
      { n: completed(cfg, "t1"), dt: 5 },
    ]);
  }

  // ------------------------------------------------------------ quiet routine runs
  {
    const d = delivery("d1", "Check the inbox", { sender: { kind: "routine", routineId: "r1" }, turnId: "t1" });
    const cfg = config({ deliveries: [d], startingDeliveries: [d], quietRoutine: true });
    add("quiet-routine-no-update", cfg, [
      { n: started(cfg, "t1") },
      { api: "requestNoUpdate", args: ["a1", "ext-a1", "t1", false], dt: 10 },
      { fire: 1, dt: 30000 },
      { n: completed(cfg, "t1", "interrupted"), dt: 5 },
    ]);
  }
  {
    const d = delivery("d1", "Check the inbox", { sender: { kind: "routine", routineId: "r1" }, turnId: "t1" });
    const cfg = config({ deliveries: [d], startingDeliveries: [d], quietRoutine: true });
    add("quiet-routine-waits-for-tools", cfg, [
      { n: started(cfg, "t1") },
      { n: itemStarted(cfg, "t1", tool("cmd1", "inProgress")), dt: 5 },
      { api: "requestNoUpdate", args: ["a1", "ext-a1", "t1", false], dt: 10 },
      { fire: 1, dt: 30000 },
      { n: itemCompleted(cfg, "t1", tool("cmd1")), dt: 10 },
      { fire: 2, dt: 30000 },
      { api: "requestNoUpdate", args: ["a1", "ext-a1", "t1", false], dt: 10 },
      { fire: 3, dt: 30000 },
      { n: completed(cfg, "t1"), dt: 5 },
    ]);
  }
  {
    const d = delivery("d1", "Check the inbox", { sender: { kind: "routine", routineId: "r1" }, turnId: "t1" });
    const cfg = config({ deliveries: [d], startingDeliveries: [d], quietRoutine: true, routine: true });
    add("routine-failure-reported", cfg, [
      { n: started(cfg, "t1") },
      { api: "reportRoutineFailure", args: ["a1", "t1", "The inbox could not be read.", false], dt: 10 },
      { api: "requestNoUpdate", args: ["a1", "ext-a1", "t1", false], dt: 10 },
      { n: itemCompleted(cfg, "t1", message("msg1", "The inbox could not be read.")), dt: 10 },
      { n: completed(cfg, "t1"), dt: 5 },
    ]);
  }
  {
    const cfg = config({ channel: "ch1", execution: true });
    add("quiet-channel-run", cfg, [
      { n: started(cfg, "t1") },
      { api: "requestNoUpdate", args: ["a1", "ext-a1", "t1", true], dt: 10 },
      { n: itemCompleted(cfg, "t1", message("msg1", "Nothing new.")), dt: 10 },
      { n: completed(cfg, "t1"), dt: 5 },
    ]);
  }

  // ------------------------------------------------------------ the end of turns from outside
  {
    const cfg = config({ clients: { c1: {}, c2: {} } });
    add("interrupt-turns-of-client", cfg, [
      { n: started(cfg, "t1") },
      { n: itemStarted(cfg, "t1", message("msg1", "")), dt: 5 },
      { n: delta(cfg, "t1", "msg1", "Working"), dt: 5 },
      { n: N("codebot/background-work", { threadId: T(cfg), running: true }), dt: 5 },
      { api: "interruptTurnsOf", client: "c1", dt: 50 },
    ]);
  }
  {
    const cfg = config();
    add("interrupt-keeps-recoverable", cfg, [
      { n: started(cfg, "t1") },
      { n: errorEvent(cfg, "t1", "This request was blocked.", { codexErrorInfo: "cyberPolicy" }), dt: 10 },
      { api: "interruptTurnsOf", client: "c1", keepRecoverable: true, dt: 50 },
    ]);
  }
  {
    const cfg = withReturns(checked({ check: { after: 380, result: { verdict: "done" } } }), {});
    add("interrupt-waits-for-check", cfg, [
      { n: started(cfg, "t1") },
      ...steps(cfg, "t1"),
      { n: itemCompleted(cfg, "t1", message("msg1", "Done, I fixed it.")), dt: 10 },
      { api: "interruptTurnsOf", client: "c1", dt: 50 },
    ]);
  }
  {
    const cfg = config();
    add("settle-orphaned-turn", cfg, [
      { n: started(cfg, "t1") },
      { n: itemStarted(cfg, "t1", message("msg1", "")), dt: 5 },
      { n: delta(cfg, "t1", "msg1", "Working"), dt: 5 },
      { api: "settleOrphanedTurn", args: ["a1", "ext-a1", "t1", "failed"], dt: 50 },
    ]);
  }
  {
    const cfg = config({ deliveries: [], returns: { "store.database.readActiveTurnId": "t7" } });
    add("settle-orphaned-unknown-turn", cfg, [{ api: "settleOrphanedTurn", args: ["a1", "ext-a1", "t7", "interrupted"], dt: 50 }]);
  }
  {
    const cfg = config({ returns: { "deltas.flushTurn": fail("The delta buffer failed.") } });
    add("completion-fails", cfg, [
      { n: started(cfg, "t1") },
      { n: itemCompleted(cfg, "t1", message("msg1", "Done.")), dt: 10 },
      { n: completed(cfg, "t1"), dt: 5 },
    ]);
  }

  // ------------------------------------------------------------ media, subagents, background work
  {
    const image = { id: "img1", author: "assistant", source: "assistant", status: "streaming", createdAt: "2026-01-01T00:00:00.000Z", turnId: "t1", itemType: "image_generation", text: "", imageGeneration: { prompt: "A cat", status: "generating" } };
    const cfg = config({ snapshot: baseSnapshot({ agentId: "a1", pub: "pub-a1" }, [userMessage("u1", "Draw a cat", "d1"), image]) });
    add("media-interrupted", cfg, [
      { n: started(cfg, "t1") },
      { api: "trackItem", args: ["img1", "t1"], dt: 5 },
      { n: completed(cfg, "t1", "interrupted"), dt: 5 },
    ]);
  }
  {
    const image = { id: "img1", author: "assistant", source: "assistant", status: "streaming", createdAt: "2026-01-01T00:00:00.000Z", turnId: "t1", itemType: "image_generation", text: "", imageGeneration: { prompt: "A cat", status: "generating" } };
    const cfg = config({ snapshot: baseSnapshot({ agentId: "a1", pub: "pub-a1" }, [userMessage("u1", "Draw a cat", "d1"), image]) });
    add("media-without-image", cfg, [
      { n: started(cfg, "t1") },
      { api: "trackItem", args: ["img1", "t1"], dt: 5 },
      { n: itemCompleted(cfg, "t1", message("msg1", "Here is the cat.")), dt: 5 },
      { n: completed(cfg, "t1"), dt: 5 },
    ]);
  }
  {
    const sub = (id: string, status: string, extra: any = {}) => ({ id, title: `Look at ${id}`, agentType: "explore", prompt: "Look", status, startedAt: "2026-01-01T00:00:00.000Z", endedAt: status === "running" ? null : "2026-01-01T00:00:01.000Z", steps: [{ id: `${id}-s1`, kind: "read", text: "a.ts" }], error: null, ...extra });
    const cfg = config({ provider: "claude" });
    add("subagents-stopped-at-end", cfg, [
      { n: started(cfg, "t1") },
      { n: N("turn/subagents/updated", { threadId: T(cfg), turnId: "t1", subagents: [sub("s1", "running"), sub("s2", "completed")] }), dt: 5 },
      { n: N("turn/subagents/updated", { threadId: T(cfg), turnId: "t1", subagents: [sub("s1", "running"), sub("s2", "completed"), sub("s3", "running", { background: true })] }), dt: 5 },
      { n: itemCompleted(cfg, "t1", message("msg1", "Started the helpers.")), dt: 5 },
      { n: completed(cfg, "t1"), dt: 5 },
    ]);
  }
  {
    const cfg = config({ agentThreads: {}, returns: {} });
    const child = "child-1";
    add("codex-subagents", cfg, [
      { n: started(cfg, "t1") },
      {
        n: itemCompleted(cfg, "t1", { type: "collabAgentToolCall", id: "col1", tool: "spawnAgent", status: "completed", prompt: "Review the diff\nCarefully", model: "gpt-5", receiverThreadIds: [child], agentsStates: {} }),
        dt: 5,
      },
      { n: N("turn/started", { threadId: child, turn: { id: "ct1" } }), dt: 5 },
      { n: N("item/completed", { threadId: child, turnId: "ct1", item: { type: "commandExecution", id: "cc1", command: "git diff", status: "completed" } }), dt: 5 },
      { n: N("item/completed", { threadId: child, turnId: "ct1", item: { type: "agentMessage", id: "cm1", text: "The diff is fine." } }), dt: 5 },
      { n: N("turn/completed", { threadId: child, turn: { id: "ct1", status: "completed" } }), dt: 5 },
      { n: itemCompleted(cfg, "t1", message("msg1", "The reviewer is done.")), dt: 5 },
      { n: completed(cfg, "t1"), dt: 5 },
    ]);
  }
  {
    const cfg = config();
    const process = (status: string) => ({ id: "p1", kind: "shell", title: "npm run dev", command: "npm run dev", status, startedAt: "2026-01-01T00:00:00.000Z", endedAt: status === "running" ? null : "2026-01-01T00:01:00.000Z", exitCode: status === "running" ? null : 0, summary: null, output: null });
    add("background-processes", cfg, [
      { n: started(cfg, "t1") },
      { n: N("codebot/background-process", { threadId: T(cfg), process: process("running") }), dt: 5 },
      { n: N("codebot/background-work", { threadId: T(cfg), running: true }), dt: 5 },
      { n: itemCompleted(cfg, "t1", message("msg1", "The server runs.")), dt: 5 },
      { n: completed(cfg, "t1"), dt: 5 },
      { n: N("codebot/background-process", { threadId: T(cfg), process: process("completed") }), dt: 5 },
      { n: N("codebot/background-work", { threadId: T(cfg), running: false, closed: true, lost: true }), dt: 5 },
    ]);
  }
  {
    const cfg = config({ clients: { c1: { wakeAfterLostWork: true } } });
    add("background-work-lost-wakes", cfg, [
      { n: started(cfg, "t1") },
      { n: N("codebot/background-work", { threadId: T(cfg), running: true }), dt: 5 },
      { n: itemCompleted(cfg, "t1", message("msg1", "Started.")), dt: 5 },
      { n: completed(cfg, "t1"), dt: 5 },
      { n: N("codebot/background-work", { threadId: T(cfg), running: false, closed: true, lost: true }), dt: 5 },
    ]);
  }
  {
    // work in the background stops the plan continuation when the client wakes the agent itself
    const cfg = config({ clients: { c1: { wakesAfterBackgroundWork: true } }, returns: { "planContinuation.consider": { kind: "nextStep", current: 2, limit: 5 } } });
    add("background-work-wakes-agent", cfg, [
      { n: started(cfg, "t1") },
      { n: N("codebot/background-work", { threadId: T(cfg), running: true }), dt: 5 },
      ...steps(cfg, "t1"),
      { n: itemCompleted(cfg, "t1", message("msg1", "Started the build.")), dt: 5 },
      { n: completed(cfg, "t1"), dt: 5 },
    ]);
  }

  // ------------------------------------------------------------ compaction
  {
    const cfg = config({ contextCompaction: "events", returns: { "compaction.runTimeoutMs": 90000 } });
    add("compaction-deadline", cfg, [
      { n: started(cfg, "t1") },
      { n: itemStarted(cfg, "t1", { type: "contextCompaction", id: "cc1" }), dt: 5 },
      { fire: 1, dt: 90000 },
      { n: completed(cfg, "t1", "interrupted"), dt: 5 },
    ]);
  }
  {
    const cfg = config({ contextCompaction: "events", returns: { "compaction.runTimeoutMs": 90000 } });
    add("compaction-completes", cfg, [
      { n: started(cfg, "t1") },
      { n: itemStarted(cfg, "t1", { type: "contextCompaction", id: "cc1" }), dt: 5 },
      { n: itemCompleted(cfg, "t1", { type: "contextCompaction", id: "cc1" }), dt: 500 },
      { n: itemCompleted(cfg, "t1", message("msg1", "Continuing.")), dt: 5 },
      { n: completed(cfg, "t1"), dt: 5 },
    ]);
  }
  {
    // the connection drops during compaction: the turn continues after it
    const cfg = config({ contextCompaction: "events", returns: { "planContinuation.afterFailedCompaction": { kind: "compaction" } } });
    add("compaction-failure-continues", cfg, [
      { n: started(cfg, "t1") },
      ...steps(cfg, "t1"),
      { n: itemStarted(cfg, "t1", { type: "contextCompaction", id: "cc1" }), dt: 5 },
      { n: errorEvent(cfg, "t1", "stream disconnected before completion: error sending request"), dt: 10 },
      { n: completed(cfg, "t1", "failed"), dt: 5 },
    ]);
  }

  // ------------------------------------------------------------ other notifications
  {
    const cfg = config({ returns: { "store.database.listProviderSessions": [{ id: "s1", externalSessionId: "ext-a1", provider: "codex", createdAt: "2025-12-31T00:00:00.000Z" }] } });
    add("usage-collected", cfg, [
      { n: started(cfg, "t1") },
      { n: N("thread/tokenUsage/updated", { threadId: T(cfg), turnId: "t1", tokenUsage: { modelContextWindow: 200000, last: { totalTokens: 1000 }, total: { totalTokens: 1000 } } }), dt: 30 },
      { n: itemCompleted(cfg, "t1", { type: "toolCall", id: "sk1", name: "Skill", skill: "pdf", status: "completed" }), dt: 5 },
      { n: itemCompleted(cfg, "t1", message("msg1", "Ok")), dt: 10 },
      { n: completed(cfg, "t1"), dt: 10 },
    ]);
  }
  {
    const cfg = config();
    add("account-login-completed", cfg, [{ n: N("account/login/completed", { loginId: "l1", success: true }) }, { n: N("account/rateLimits/updated", { rateLimits: { primary: { usedPercent: 10 } } }), dt: 5 }]);
  }
  {
    const cfg = config({
      returns: {
        "instructions.finishTurn": { path: "/work/AGENTS.md", before: "Old rules", after: "New rules" },
        "memories.finishTurn": { a1: [{ memoryId: "mem1", action: "saved", text: "The user likes tests." }, { memoryId: "mem2", action: "updated", text: "Tests run with bun.", previousText: "Tests run with npm." }] },
      },
    });
    add("instructions-and-memories", cfg, [
      { n: started(cfg, "t1") },
      { n: itemCompleted(cfg, "t1", message("msg1", "Updated my notes.")), dt: 10 },
      { n: completed(cfg, "t1"), dt: 5 },
    ]);
  }
  {
    const cfg = config();
    add("sign-in-expired", cfg, [
      { n: started(cfg, "t1") },
      { n: errorEvent(cfg, "t1", "Your Codex sign-in expired. Sign in again to continue."), dt: 10 },
      { n: completed(cfg, "t1", "failed"), dt: 5 },
    ]);
  }
  {
    const cfg = config({ reserve: true });
    add("compaction-requested-after-turn", cfg, [
      { n: started(cfg, "t1") },
      { n: itemCompleted(cfg, "t1", message("msg1", "See /work/out/report.md for the report.")), dt: 10 },
      { n: completed(cfg, "t1"), dt: 5 },
    ]);
  }
  {
    // the agent is removed: its background processes and file history go
    const cfg = config();
    add("forget-agent", cfg, [{ n: started(cfg, "t1") }, { api: "forgetAgent", args: ["a1"], dt: 5 }]);
  }
}
