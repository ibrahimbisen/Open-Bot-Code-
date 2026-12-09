// Valid current-shape events for every `isAgentEvent` / `isTeamRealtimeEvent` type, with the deep nested shapes
// (conversation messages with every optional field, queue, waits, tasks, runtime snapshot, colors, pins ...).
import { A, T, attachment, message, queueDelivery, readState, type Sample } from "./adapter-samples";
import { choiceBlock, confirmBlock, formBlock, quickBlock, subagent } from "./adapter-samples-features";
import { S } from "./event-samples";

export const V: Sample[] = S.filter((sample: any) => !["conversation", "conversation-page", "sidebar-layout-changed"].includes(sample.value.type));
const ev = (value: any) => V.push({ id: `event ${value.type} #${V.length}`, method: "EVENT", path: "/event", kind: "res", status: 200, value });

const full = {
  ...message,
  reaction: "\u{1F44D}",
  reactions: [{ emoji: "\u{2764}\u{FE0F}", actor: { kind: "agent", agentId: "agent-2" } }, { emoji: "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}", actor: { kind: "user" } }],
  senderMember: { id: "m1", name: "Ann" }, steered: true, voiceRecording: attachment,
  videoGeneration: { prompt: "p", aspectRatio: "landscape", durationSeconds: 5, resolution: "720p", error: "e" },
  plan: { explanation: "why", steps: [{ id: "s1", text: "do", status: "pending" }, { id: "s2", text: "more", activeText: "doing", status: "inProgress" }] },
  subagents: [subagent],
  memoryChanges: [{ memoryId: "mem1", action: "saved", text: "t" }, { memoryId: "mem2", action: "updated", text: "n", previousText: "o" }],
  instructionsChange: { before: "a", after: "b" }, skillSuggestion: { name: "Skill" }, uiBlock: confirmBlock,
  trace: {
    startedAt: T, endedAt: null, tokens: 5, cachedInput: 2, costUsd: 0.25,
    steps: [{ id: "st1", kind: "tool", text: "x", command: "ls", recipientAgentIds: ["agent-2"], startedAt: T, endedAt: T, failed: true, error: "e", activity: "reading", targets: ["a", "b"] }, { id: "st2", kind: "message", startedAt: T, endedAt: null }],
  },
};
const snapshot = (messages: unknown[], extra: Record<string, unknown> = {}) => ({ agentId: "agent-1", threadId: "th1", activeTurnId: "t1", revision: 5, messages, ...extra });
const small = { id: "m9", author: "user", text: "hi", createdAt: T, status: "streaming" };
ev({ type: "conversation", snapshot: snapshot([full, small, { ...full, id: "f2", uiBlock: formBlock, reaction: null, reactions: [], replyToMessageId: null }, { ...small, id: "f3", uiBlock: quickBlock }, { ...small, id: "f4", uiBlock: choiceBlock, source: "routine", author: "system" }]) });
ev({ type: "conversation-page", page: snapshot([small], { threadId: null, activeTurnId: null, readState, pageInfo: { hasOlder: true, olderCursor: "c1", olderCount: 4, oldestAt: T }, references: { r1: { ...small, id: "r1" } } }) });
ev({ type: "conversation-page", page: snapshot([small], { pageInfo: { hasOlder: false, olderCursor: null }, references: {} }) });
const delivery = { ...queueDelivery, editing: true, expectsReply: false, steerFallback: "steer-failed", status: "running", position: null, turnId: "t1", error: "e" };
ev({ type: "queue-changed", snapshot: { agentId: "agent-1", deliveries: [queueDelivery, delivery, { ...delivery, sender: { kind: "agent", agentId: "agent-2" } }, { ...delivery, sender: { kind: "user" } }], hold: { reason: "channel-task", channelId: "c1", channelName: "Chan", agentId: "agent-2" }, welcome: true } });
ev({ type: "queue-changed", snapshot: { agentId: "agent-1", deliveries: [], hold: { reason: "provider-restart", provider: "codex" } } });
ev({ type: "queue-changed", snapshot: { agentId: "agent-1", deliveries: [], hold: { reason: "sign-in", provider: "acme-ai" } } });
ev({ type: "queue-changed", snapshot: { agentId: "agent-1", deliveries: [], hold: null } });
ev({ type: "waits-changed", snapshot: { agentId: "agent-1", waits: [{ id: "w1", agentId: "agent-1", note: "n", requestMessageId: "m1", requestText: "t", routineId: null, createdAt: T, wokenAt: T, wakeDeliveryId: "d1" }, { id: "w2", agentId: "agent-1", note: "n", requestMessageId: "m1", requestText: "t", routineId: "r1", createdAt: T, wokenAt: null, wakeDeliveryId: null }] } });
const task = { id: "t1", agentId: "agent-1", threadId: "th1", origin: "user", title: "Do", state: "running", outcome: null, hold: null, activeTurnId: "u1", progress: "half", error: null, queuedMessages: [{ deliveryId: "d1", text: "q", createdAt: T }], createdAt: T, updatedAt: T, closedAt: null };
ev({ type: "agent-tasks-changed", snapshot: { agentId: "agent-1", limit: 8, tasks: [task, { ...task, id: "t2", state: "closed", outcome: "failed", hold: "task-limit", progress: null, error: "x", closedAt: T, queue: [queueDelivery], awaitedReplies: [{ messageId: "m1", recipientAgentId: "a2", status: "starting" }], branch: { sourceTaskId: null, sourceTitle: "S", sourceMessageId: "m1", throughMessageId: "m2" }, routineId: "r1" }, { ...task, id: "t3", origin: "agent", branch: null, routineId: null, state: "queued", hold: "sign-in" }] } });
ev({ type: "agent-task-conversation", taskId: "t1", snapshot: snapshot([full, small]) });
ev({ type: "agent-task-conversation-delta", taskId: "t1", agentId: "agent-1", threadId: "th1", turnId: "u1", messageId: "m1", delta: "hi", createdAt: T, revision: 3 });
ev({ type: "thread-turn-completed", taskId: "t1", routine: false, turn: { type: "turn-completed", agentId: "agent-1", threadId: "th1", turnId: "t1", status: "completed", origin: "user", quiet: true, continues: true } });
ev({ type: "turn-started", agentId: "agent-1", threadId: "th1", turnId: "t1" });
ev({ type: "turn-completed", agentId: "agent-1", threadId: "th1", turnId: "t1", status: "failed", origin: "unknown" });
ev({ type: "turn-progress", agentId: "agent-1", threadId: "th1", turnId: "t1", detail: "working", running: true, activity: "reading", error: "e" });
const question = { id: "a", header: "H", question: "Q?", detail: "d", isSecret: false, multiSelect: true, options: [{ label: "L", description: "D" }] };
ev({ type: "prompt", requestId: 4, agentId: "agent-1", threadId: "th1", turnId: "t1", questions: [question, { ...question, id: "b", options: null, isSecret: true }], detached: true });
ev({ type: "agent-input-resolved", kind: "prompt", requestId: "r", agentId: "agent-1" });
const secret = { method: "authenticator", origin: "https://example.com", digits: 6, requiresReload: true };
ev({ type: "browser-takeover-requested", request: { requestId: 9, agentId: "agent-1", threadId: "th1", turnId: "t1", tabId: "tab1", secret, reason: "sign-in-blocked", vaultSkip: "login-choice" } });
ev({ type: "approval", approval: { requestId: "r7", agentId: "agent-1", threadId: "th1", turnId: "t1", kind: "permissions", command: null, cwd: null, reason: null, grantRoot: "/g", permissions: { fileSystem: { read: ["/a"], write: ["/b"] }, network: false } } });
const state = { agentId: "agent-1", threadId: "th1", usage: { usedTokens: 10, windowTokens: 100, autoCompactAt: 0.5, nativeManaged: false, estimated: true, categories: [{ category: "tools", tokens: 3 }, { category: "other", tokens: 1 }] }, compaction: { id: "c1", startedAt: 5, status: "running", beforeTokens: 9, afterTokens: 4, expectedMs: 100, reason: "cacheExpiry" } };
const modelChoice = { provider: "codex", model: "gpt-5.1", providerAccountId: "default" };
ev({
  type: "runtime-snapshot",
  snapshot: {
    agents: [{ id: "agent-1", name: "Bot", notifications: true, preview: "hi", updatedAt: T, avatarSeed: "seed:1", avatarHue: 30, avatarUrl: "https://example.com/a.png" }],
    activeTurns: [{ agentId: "agent-1", threadId: "th1", turnId: "t1" }], work: [{ id: "w1", agentId: "agent-1", turnId: null, status: "failed", text: "x", error: "e" }],
    latestMessages: [{ agentId: "agent-1", id: "m1", text: "t", createdAt: T }], attentionComplete: true,
    pendingPrompts: [{ requestId: "q1", agentId: "agent-1", threadId: "th1", turnId: "t1", questions: [{ ...question, options: [{ label: "L", description: "D" }] }], detached: true }],
    pendingApprovals: [{ requestId: 7, agentId: "agent-1", threadId: "th1", turnId: "t1", kind: "command", command: "ls", cwd: "/w", reason: "r", grantRoot: null, truncated: true, permissions: { fileSystem: { read: ["/a"], write: [] }, network: true } }],
    pendingBrowserTakeovers: [{ requestId: "r1", agentId: "agent-1", threadId: "th1", turnId: "t1", tabId: "tab1", secret }],
    failedTurns: [{ agentId: "agent-1", turnId: "t2" }],
    contextStates: [state, { ...state, threadId: "th2", compaction: null, usage: null }], threadContextStates: [state],
    usageLimits: [{ agentId: "agent-1", resetsAt: 5 }, { agentId: "agent-2", resetsAt: null }], usageLimitedModels: [modelChoice], failedModels: [{ provider: "claude", model: "opus" }],
    subagentTurns: [{ agentId: "agent-1", turnId: "t1", running: 2, since: 4 }, { agentId: "agent-1", turnId: "t2" }],
    backgroundWork: [{ agentId: "agent-1", taskId: null, since: 5 }, { agentId: "agent-2", taskId: "t1", since: 6 }],
    backgroundProcesses: [{ agentId: "agent-1", id: "p1", kind: "shell", title: "t", command: "ls", status: "completed", startedAt: T, endedAt: T, exitCode: 0, summary: "s", output: "o" }, { agentId: "agent-1", id: "p2", kind: "k", title: "t", command: null, status: "running", startedAt: T, endedAt: null, exitCode: null, summary: null, output: null }],
  },
});
ev({ type: "browser-changed", tabs: [], activeTabId: null });
ev({ type: "browser-user-control-changed", tabIds: ["t1"] });
ev({ type: "browser-page-state-changed", tabs: [{ tabId: "t1", canGoBack: true, canGoForward: false }] });
ev({ type: "browser-http-sign-in-changed", tabs: [{ tabId: "t1", origin: "https://example.com", refused: false }] });
ev({ type: "browser-permissions-changed", requests: [{ tabId: "t1", id: "p1", origin: "https://example.com", permission: "geolocation" }] });
ev({ type: "error", agentId: "agent-1", code: "boom", message: "failed", provider: "claude", model: "m", link: "https://example.com/x" });
ev({ type: "usage-limit-reached", agentId: "agent-1", provider: "codex", resetsAt: 12.5, agentCount: 2 });
ev({ type: "usage-limit-reached", agentId: "agent-1", provider: "codex", resetsAt: null, agentCount: 0 });
ev({ type: "leftover-reminder", kind: "job-ask", provider: "grok", leftPercent: 40.5, resetsAt: null, job: "j" });
ev({ type: "subagent-failed", agentId: "agent-1", threadId: "th1", turnId: "t1", subagentId: "s1", title: "T" });
ev({ type: "channels-changed", channelId: "c1", revision: 7 });
for (const type of ["memories-changed", "routines-changed", "agent-session-settings-changed", "message-pins-changed", "skills-changed", "routine-flows-changed"]) ev({ type, agentId: "agent-1" });
ev({ type: "workflows-changed", workflowId: "w1", agentId: "agent-1" });
ev({ type: "workflows-changed", workflowId: "w1" });
for (const type of ["crm-changed", "vault-changed", "browser-profiles-changed", "host-turn-limits-changed", "library-folders-changed", "workflow-folders-changed", "usage-credits-changed", "codebot-credits-changed"]) ev({ type });
ev({ type: "channel-memories-changed", channelId: "c1" });
ev({ type: "channel-routines-changed", channelId: "c1" });
ev({ type: "hidden-agents-changed", agents: [{ agentId: "a1", hiddenAt: T }, { agentId: "a2", hiddenAt: "2026-01-01" }] });
ev({ type: "agent-colors-changed", agents: [{ agentId: "a1", color: "#a1b2c3" }, { agentId: "a2", color: "#000000" }] });
ev({ type: "chat-colors-changed", agents: [{ agentId: "a1", color: "#a1b2c3" }], members: [{ memberId: "m1", color: "#000000" }, { memberId: "m2", color: "#ffffff" }] });
ev({ type: "agent-notification-levels-changed", server: "needs-me", agents: [{ agentId: "a1", level: "all" }, { agentId: "a2", level: "nothing" }] });
ev({ type: "agent-notification-levels-changed", server: null, agents: [] });
ev({ type: "sidebar-pins-changed", items: [{ kind: "agent", id: "a1" }, { kind: "channel", id: "a1" }], updatedAt: T });
ev({ type: "sidebar-pins-changed", items: [], updatedAt: null });
ev({ type: "agent-access-changed", revision: 4 });
ev({ type: "sidebar-layout-changed", layout: { revision: 3, sections: [{ id: "s1", name: "Work" }, { id: "s2", name: "Play", parentId: "s1" }], order: ["people", "s1", "unassigned", "s2"], agentAssignments: { "agent-1": "s1" }, agentOrder: ["agent-1", "agent-2"] } });
ev({ type: "usage-changed", usage: { limits: [] } });
ev({ type: "status", status: { x: 1 } });
ev({ type: "browser-control-changed", state: { a: 1 } });
ev({ type: "team-presence", snapshot: { serverId: null, updatedAt: T, members: [{ id: "m1", username: "ann", email: null, name: null, avatarUrl: "http://example.com/a.png", chatColor: "#112233", role: "owner", createdAt: T, disabled: false, online: true, typingAgentId: null }] } });
ev({ type: "team-direct-typing", senderMemberId: "m1", recipientMemberId: "m2", typing: false });
void A;
