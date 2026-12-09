// Valid samples of the feature routes that the v4..v8 adapters handle themselves (current shape).
import { A, T, bot, message, queueDelivery, readState, tab, type Sample } from "./adapter-samples";

export const FEATURE_SAMPLES: Sample[] = [];
const req = (method: string, path: string, value: unknown) =>
  FEATURE_SAMPLES.push({ id: `req ${method} ${path} #${FEATURE_SAMPLES.length}`, method, path, kind: "req", status: 200, value });
const res = (method: string, path: string, value: unknown, status = 200) =>
  FEATURE_SAMPLES.push({ id: `res ${method} ${path} ${status} #${FEATURE_SAMPLES.length}`, method, path, kind: "res", status, value });

const layout = { revision: 3, sections: [{ id: "s1", name: "Work" }, { id: "s2", name: "Play", parentId: "s1" }], order: ["people", "s1", "unassigned", "s2"], agentAssignments: { "agent-1": "s1" }, agentOrder: ["agent-1", "agent-2"] };
const UUID = "123e4567-e89b-42d3-a456-426614174000";
const draft = { name: "Bot", title: "Helper", description: "does things", avatarSeed: "seed:1", avatarHue: 30, sectionId: null };
const totals = { uncachedInput: 10, cachedInput: null, cacheCreation: 3, output: 7, processedTokens: 20, estimatedCostUsd: 0.5, sessions: 2, userMessages: 3, assistantMessages: 4, turns: 5, missingUsageTurns: 0, unpricedRecords: 1, incompleteRecords: 0 };
const range = { startDate: "2026-08-01", endDate: "2026-08-30", timeZone: "Europe/Paris", collectionStartedAt: T, updatedAt: T };
const agentAnalytics = {
  agentId: "agent-1", ...range, totals,
  daily: [{ ...totals, date: "2026-08-29" }, { ...totals, date: "2026-08-30" }],
  models: [{ ...totals, provider: "codex", model: "gpt-5", share: 0.75 }],
};
const hostAnalytics = {
  ...range, agentId: "agent-1", totals,
  daily: [{ ...totals, date: "2026-08-30" }],
  models: [{ ...totals, provider: "claude", model: "opus", share: 1 }],
  agents: [{ ...totals, agentId: "agent-1", share: 0.5 }],
  providerDaily: [{ date: "2026-08-30", provider: "codex", processedTokens: 5, cachedInput: 2, estimatedCostUsd: null }, { date: "2026-08-29", provider: "claude", processedTokens: 6, estimatedCostUsd: 0.1 }],
  skills: [{ skill: "docs", loads: 2, tokens: 30, estimatedCostUsd: null, agents: 1, share: 0.4 }],
};
const setup = { platform: "darwin", hostName: "Mac", username: "ann", checkedAt: T, screenRecording: "allowed", accessibility: "blocked", service: "checking", displays: "allowed", guiSession: "not-checked", restartRequired: false, activeSessions: 1, message: null };
const queueMarked = { agentId: "agent-1", deliveries: [{ ...queueDelivery, editing: true, expectsReply: false }, { ...queueDelivery, id: "d2", expectsReply: true }, { ...queueDelivery, id: "d3" }] };

// ---- requests
req("POST", "/v1/remote-screen/setup", {});
req("POST", "/v1/remote-screen/test", { sessionId: "abc-1", action: "start" });
req("POST", "/v1/remote-screen/test", { sessionId: "abc-1", action: "stop" });
req("POST", "/v1/browser-secrets/respond", { requestId: "r1", agentId: "agent-1", decision: "submit", secret: "s3cret" });
req("POST", "/v1/browser-secrets/respond", { requestId: 7, agentId: "agent-1", decision: "cancel" });
req("POST", "/v1/browser-secrets/respond", { requestId: "r2", agentId: "agent-1", decision: "takeover" });
req("POST", "/v1/browser/load", { tabId: "tab1", url: "https://example.com/p?q=1" });
req("POST", "/v1/browser/view/sessions", { tabId: "tab1" });
req("POST", `${A}/queue/edit`, { action: "begin", deliveryId: "d1", editId: "e1" });
req("POST", `${A}/queue/edit`, { action: "cancel", deliveryId: "d1", editId: "e1" });
req("POST", `${A}/queue/edit`, { action: "retain-attachments", deliveryId: "d1", editId: "e1", attachmentDraftIds: ["a1", "a2"] });
req("POST", `${A}/queue/edit`, { action: "save", deliveryId: "d1", editId: "e1", text: "new text", keepAttachmentIds: ["k1"], attachmentDraftIds: ["a1"] });
req("GET", `${A}/analytics`, {});
req("GET", "/v1/analytics", {});
req("GET", `${A}/usage`, {});
req("POST", "/v1/agents/profile/generate", { prompt: "  a friendly helper ", agentId: "agent-1", draft });
req("POST", "/v1/agents/profile/generate", { prompt: "p" });
req("POST", "/v1/agents/profile/save", { operationId: UUID, agentId: "agent-1", draft: { ...draft, name: " Bot ", avatarHue: null, sectionId: "s1" }, initialMessage: "hi" });
req("POST", "/v1/agents/profile/save", { operationId: UUID, draft, initialMessage: "first message" });
req("POST", `${A}/conversation/unread`, {});
req("POST", `${A}/duplicate`, { operationId: UUID });
req("POST", "/v1/agents", { name: "Bot", description: "d", avatarSeed: "seed", avatarHue: null, initialMessage: "hi", provider: "opencode", model: "m-1", reasoningEffort: "high" });
req("POST", "/v1/agents", { name: "Bot", description: "d", avatarSeed: "seed", avatarHue: null, initialMessage: "hi", provider: "kimi", model: "a[b]c,d=e", reasoningEffort: "ultra" });
req("POST", `${A}/messages`, { text: "go", timezone: "Europe/Paris", clientMessageId: "cm1" });
req("POST", `${A}/messages`, { text: "go", timezone: "Not/AZone", clientMessageId: "cm1" });
req("POST", `${A}/messages`, { text: "go" });

// ---- responses
res("POST", "/v1/remote-screen/setup", setup);
res("POST", "/v1/remote-screen/setup", { ...setup, platform: "linux", checkedAt: null, message: "ok" });
res("POST", "/v1/remote-screen/test", { active: true, mouse: false, keyboard: true, code: "1234" });
res("POST", "/v1/remote-screen/test", { active: false, mouse: false, keyboard: false, code: "" });
res("GET", "/v1/analytics", hostAnalytics);
res("GET", "/v1/analytics", { ...hostAnalytics, agentId: undefined, updatedAt: null, skills: undefined });
res("GET", `${A}/analytics`, agentAnalytics);
res("POST", "/v1/agents/profile/generate", { ...draft, name: " Bot " });
res("POST", "/v1/agents/profile/save", { agent: bot, layout });
res("POST", "/v1/browser/load", {});
res("POST", "/v1/browser-secrets/respond", {}, 204);
res("DELETE", "/v1/browser/view/sessions/vs1", {});
res("POST", "/v1/browser/view/sessions", { id: "vs1", tabId: "tab1", streamPath: "/v1/browser/view/sessions/vs1/stream" });
res("GET", "/v1/browser/display", { tabs: [tab, { ...tab, id: "tab2", ownerAgentId: null }], activeTabId: "tab1" });
res("GET", "/v1/browser/display", { tabs: [], activeTabId: null });
res("POST", `${A}/queue/edit`, {}, 204);
res("POST", `${A}/queue/edit`, queueMarked);
res("GET", `${A}/queue`, queueMarked);
res("GET", `${A}/conversation`, {
  agentId: "agent-1", threadId: "th1", activeTurnId: null, revision: 5, readState,
  messages: [{ ...message, plan: { explanation: "why", steps: [{ id: "s1", text: "do", status: "pending" }, { id: "s2", text: "more", activeText: "doing", status: "inProgress" }] }, senderMember: { id: "m1", name: "Ann" }, exchange: { ...message.exchange, expectsReply: true } }],
});
res("GET", `${A}/conversation-page`, {
  agentId: "agent-1", threadId: null, activeTurnId: "t1", revision: 5, readState, pageInfo: { hasOlder: false, olderCursor: null },
  messages: [{ ...message, id: "msg2", plan: { explanation: null, steps: [] } }],
  references: { msg0: { ...message, id: "msg0", senderMember: { id: "m2", name: "Bob" }, exchange: { ...message.exchange, expectsReply: false } } },
});
res("POST", `${A}/conversation/unread`, readState);
res("GET", `${A}/usage`, { limits: [{ id: "codex", primary: { usedPercent: 12.5, windowDurationMins: 300, resetsAt: 1.8e9 }, secondary: null }] });
res("POST", `${A}/duplicate`, { bot, layout }, 201);
res("POST", `${A}/duplicate`, { error: "no" }, 404);
res("GET", `${A}/analytics`, { error: "no" }, 404);

// ---- v7 and v8 features (the v4..v6 adapters ignore them)
export const confirmBlock = {
  version: 1, blockId: "b1",
  spec: { type: "confirm", title: "Sure?", danger: true, confirmHold: 1000, fields: [{ label: "Env", select: "env", options: ["dev", "prod"] }, { label: "Note", value: "x" }], preview: "p", actions: [{ id: "yes", label: "Yes", style: "primary", confirm: true }, { id: "no", label: "No" }] },
  state: { status: "answered", response: { actionId: "yes", values: { env: "dev" } }, respondedBy: { id: "m1", name: "Ann" }, respondedAt: T, outcome: "done", autoAnswer: { actionId: "yes", at: T, done: true } },
};
export const formBlock = {
  version: 1, blockId: "b2",
  spec: { type: "form", title: "Login", fields: [{ id: "user", kind: "text", label: "User", required: true, placeholder: "u" }, { id: "pw", kind: "text", label: "Password", secret: true }, { id: "mode", kind: "select", options: ["a", "b"], value: "a" }, { id: "d", kind: "date", label: "Date", value: "2026-02-28" }, { id: "s", kind: "segmented", options: ["x", "y"], label: "S" }], submit: "Go" },
  state: { status: "answered", response: { actionId: "submit", values: { user: "ann", mode: "b", d: "2026-03-01" } } },
  vault: { kind: "login", saved: { id: "v1", name: "Site", brand: "visa", last4: "4242" } }, apiKey: true, location: true,
};
export const quickBlock = { version: 1, blockId: "b3", spec: { type: "quick_replies", title: "T", options: [{ id: "a", label: "A" }, { id: "b", label: "B" }], allowText: true }, state: { status: "answered", response: { actionId: "_text", text: "hello" } } };
export const choiceBlock = { version: 1, blockId: "b4", spec: { type: "choice", title: "Pick", multiple: true, options: [{ id: "a", label: "A", meta: "m", selected: true }, { id: "b", label: "B" }], submit: "OK" }, state: { status: "pending" } };
export const subagent = { id: "sa1", title: "  Research   topic ", agentType: "explorer", prompt: "  find\n things ", status: "completed", startedAt: T, endedAt: T, steps: [{ id: "st1", kind: "search", text: "a   b" }, { id: "st2", kind: "tool", text: "  " }], error: null, background: true, taskId: "task1" };
const prompt = { ...message.questionPrompt, questions: message.questionPrompt.questions.map((q: any, i: number) => ({ ...q, multiSelect: i === 0 })) };
const conversation = (messages: unknown[], extra: Record<string, unknown> = {}) => ({ agentId: "agent-1", threadId: "th1", activeTurnId: null, revision: 5, readState, messages, ...extra });
const m = (id: string, extra: Record<string, unknown>) => ({ ...message, id, ...extra });
res("GET", `${A}/conversation`, conversation([
  m("c1", { uiBlock: confirmBlock }), m("c2", { uiBlock: formBlock }), m("c3", { uiBlock: quickBlock }), m("c4", { uiBlock: choiceBlock }),
  m("c5", { subagents: [subagent, { ...subagent, id: "sa2", taskId: undefined, background: undefined, prompt: null, agentType: null, error: "boom" }] }),
  m("c6", { questionPrompt: prompt }), m("c7", { videoGeneration: { prompt: "p", aspectRatio: "landscape", durationSeconds: 5, resolution: "720p", error: "e" } }),
  m("c8", { memoryChanges: [{ memoryId: "mem1", action: "saved", text: "t" }, { memoryId: "mem2", action: "updated", text: "n", previousText: "o" }] }),
]));
res("GET", `${A}/conversation-page`, conversation([m("c9", { uiBlock: quickBlock })], { threadId: null, activeTurnId: "t1", pageInfo: { hasOlder: true, olderCursor: "c1", olderCount: 12, oldestAt: T }, references: { r1: m("r1", { subagents: [subagent] }) } }));
res("GET", `${A}/conversation-page`, conversation([m("c10", {})], { threadId: null, activeTurnId: "t1", pageInfo: { hasOlder: false, olderCursor: null, olderCount: 0 }, references: { msg0: m("msg0", {}) } }));
res("GET", "/v1/direct/conversations/dt1/page", { threadId: "dt1", otherMemberId: "m2", messages: [], revision: 2, pageInfo: { hasOlder: true, olderCursor: "c1", oldestAt: T }, readState: { unreadCount: 0, firstUnreadMessageId: null, throughSequence: 4 } });
const window = { usedPercent: 12.5, windowDurationMins: 300, resetsAt: 1.8e9 };
const usage = { limits: [
  { id: "codex", primary: window, secondary: null, tertiary: { ...window, usedPercent: 3 }, groups: [{ name: "g", models: ["m1"], primary: window, secondary: null }] },
  { id: "claude", primary: null, secondary: null, readFailed: true },
  { id: "grok", primary: window, secondary: window, readFailed: true },
] };
res("GET", "/v1/agents/usage", usage);
res("GET", `${A}/usage`, usage);
res("GET", "/v1/agents", [{ ...bot, pendingRuntime: { provider: "claude", model: "opus-4", reasoningEffort: "high", providerAccountId: "default" } }, { ...bot, id: "agent-2" }, { ...bot, id: "agent-3", pendingRuntime: { provider: "kimi", model: "m", reasoningEffort: "high" } }]);
res("GET", `${A}/queue`, { ...queueMarked, hold: { reason: "provider-restart", provider: "claude" } });
res("GET", `${A}/queue`, { ...queueMarked, hold: { reason: "sign-in", provider: "codex" } });
res("POST", `${A}/queue/edit`, { ...queueMarked, hold: { reason: "provider-restart", provider: "Bad_Id" } });
